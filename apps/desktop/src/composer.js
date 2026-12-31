'use strict'

const composer=$('composer')
const promptField=$('prompt')
const agentPicker=$('aiAgent')
const modePicker=$('promptMode')
const promptDrafts=new Map()
let promptKey=''
const turns=new Map()
const deliveries=new Map()
const remindedDeliveries=new Map()
const permissionReminders=new Map()
const deliveryTarget=item=>JSON.stringify([item.projectId,item.provider,item.threadId,item.hostScope])
function canRedeliver(item){
  return item&&item.responseMode==='skill'&&!item.endedAt&&!item.receivedAt&&(
    ['waiting','queued','failed','reconcile'].includes(item.status)||
    (item.status==='created'&&item.delivery?.warning))
}
function redeliverButton(id){
  return `<button type="button" data-do="redeliver" data-id="${escapeHTML(id)}" class="link" ${canRedeliver(deliveries.get(id))?'':'hidden'}>${tr('重新唤醒')}</button>`
}
function remindDeliveries(items){
  const now=Date.now()/1000
  const processing=new Set(items.filter(item=>item.kind==='permission'&&!item.endedAt&&
    (item.status==='assisting'||(['received','approved'].includes(item.status)&&now-item.updatedAt<600))).map(deliveryTarget))
  const pending=new Set(items.filter(item=>item.kind==='permission'&&canRedeliver(item)).map(deliveryTarget))
  for(const key of permissionReminders.keys()){
    if(!pending.has(key))permissionReminders.delete(key)
  }
  for(const key of processing){
    if(pending.has(key)&&permissionReminders.get(key)!==Infinity)permissionReminders.set(key,now)
  }
  for(const item of items){
    if(!canRedeliver(item)||item.projectId!==data.groupId)continue
    const since=item.delivery?.deferredAt??item.updatedAt
    if(now-since<120||remindedDeliveries.get(item.requestId)===since)continue
    const key=deliveryTarget(item)
    if(processing.has(key))continue
    if(item.kind==='permission'){
      if(now-(permissionReminders.get(key)??0)<120)continue
      permissionReminders.set(key,Infinity)
    }
    remindedDeliveries.set(item.requestId,since)
    const flow=data.flows.find(flow=>flow.id===item.workflow)
    toast((flow?.name||tr('工作流'))+' · '+(providerNames[item.provider]||'Agent')+tr(' 超过 2 分钟未签收，可核对原会话后重新唤醒'))
    break
  }
}
let readingDeliveries=false

function deliveryLabel(item){
  if(item.status==='created'&&item.delivery?.warning)return tr('等待原会话 · ')+escapeHTML(statusText(item.delivery.warning))
  return ({created:tr('待投递'),sending:tr('正在投递'),queued:tr('已入队'),waiting:tr('等待原会话领取'),
    user:tr('等待用户审批'),approved:tr('已批准'),assisting:tr('前台执行中'),paused:tr('等待恢复'),
    received:tr('已接收'),running:tr('执行中'),completed:tr('已完成'),failed:tr('投递失败'),
    cancelled:tr('已取消'),reconcile:tr('超时或回执不明 · 待核对')})[item.status]||tr('等待接收')
}

function clearSentDraft({key,message}){
  if(key&&promptDrafts.get(key)===message.text){
    promptDrafts.delete(key)
    if(key===promptKey&&promptField.value===message.text)promptField.value=''
  }
}

async function receiveAnswer(turn,result){
  const {workflow,requestId}=turn.message
  if(result.requestId!==requestId||result.workflow!==workflow||
    turn.delivery&&(result.session?.sessionId!==turn.delivery.threadId||result.session?.provider!==turn.delivery.provider))throw Error(tr('收到的回复与当前请求不符'))
  const {operations,...reply}=result
  turn.reply=reply
  if(operations!=null&&(!Array.isArray(operations)||operations.length)){
    if(!Array.isArray(operations))throw Error(tr('Agent 返回的 operations 需要为数组'))
    // The core verifies the saved answer and the canvas the agent saw. Older
    // replies can have stale=true solely because another workflow changed.
    const saved=turn.delivery||result.transport==='resume'
    const revision=storage.revision
    if(saved)turn.reviewRevision=revision
    else if(result.stale||turn.message.revision!==revision)throw Error(tr('画布已更新，请根据当前画布重新生成提案'))
    const proposal={requestId,workflow,revision,operations}
    const preview=await services.workflowProposal({proposal,confirmation:null})
    if(turns.get(workflow)!==turn||saved&&turn.reviewRevision==null)return
    if(revision!==storage.revision){
      if(saved)return // The next inbox poll will preview the new revision.
      throw Error(tr('画布已更新，请根据当前画布重新生成提案'))
    }
    turn.preview={...preview,proposal}
  }
  clearSentDraft(turn)
}

function restoreSessionRequests(items){
  deliveries.clear()
  for(const item of items){
    const {workflow,requestId,revision}=item
    if(item.projectId!==data.groupId)continue
    if(!item.endedAt)deliveries.set(requestId,item)
    if(item.kind!=='compose')continue
    let turn=turns.get(workflow)
    if(!turn?.pending&&turn?.message?.requestId===requestId){
      if(turn.receiving||turn.reviewRevision==null||turn.reviewRevision===storage.revision)continue
      turn=null
    }
    if(turn?.pending&&(!turn.delivery||turn.message.requestId!==requestId))continue
    if(turn?.delivery?.requestId!==requestId){
      if(item.endedAt&&item.status!=='completed')continue
      turn={message:{workflow,requestId,revision,agent:'main'},pending:true,dispatched:true,reply:turn?.reply}
      turns.set(workflow,turn)
    }
    const changed=turn.delivery?.status!==item.status||turn.delivery?.updatedAt!==item.updatedAt
    turn.delivery=item
    if(!turn.pending||turn.receiving)continue
    if(item.endedAt){
      turn.pending=false
      if(item.status==='completed'){
        turn.receiving=true
        receiveAnswer(turn,item.result).catch(error=>{turn.error=error.message||String(error)})
          .finally(()=>{
            turn.receiving=false
            if(active?.id===workflow&&turns.get(workflow)===turn)showResponse()
          })
      }
    }
    if(changed&&storage.ready&&active?.id===workflow)showResponse()
  }
}

async function pollSessionRequests(){
  if(readingDeliveries||!storage.ready||!data.groupId||!services.sessionRequests)return
  const group=data.groupId
  const ids=[...turns.values()].filter(t=>t.delivery&&t.pending&&t.delivery.projectId===group).map(t=>t.message.requestId)
  readingDeliveries=true
  try{
    const items=await services.sessionRequests({ids})
    if(group!==data.groupId||!Array.isArray(items))return
    restoreSessionRequests(items)
    for(const id of remindedDeliveries.keys()){
      if(!canRedeliver(deliveries.get(id)))remindedDeliveries.delete(id)
    }
    remindDeliveries(items)
    for(const control of document.querySelectorAll('[data-do="redeliver"]')){
      control.hidden=!canRedeliver(deliveries.get(control.dataset.id))
    }
    for(const status of document.querySelectorAll('[data-delivery]')){
      const item=deliveries.get(status.dataset.delivery)
      if(item)status.textContent=deliveryLabel(['failure','notice'].includes(item.kind)?{status:item.status}:item)
    }
  }catch(error){
    if(ids.length&&turns.get(active?.id)?.delivery)$('promptError').textContent=error.message||tr('读取投递状态失败')
  }finally{readingDeliveries=false}
}

function deliveryActions(id,coordination=false){
  if(!id)return ''
  const item=deliveries.get(id)
  return `<div class="row"><small data-delivery="${escapeHTML(id)}">${item?deliveryLabel(item):tr('原会话')}</small>
    ${button('openDelivery',tr('打开原会话'),'link',id)}
    ${button('copyDelivery',tr('复制领取指令'),'link',id)}
    ${redeliverButton(id)}
    ${coordination?button('cancelDelivery',tr('取消投递'),'link danger',id):''}</div>`
}

async function handleDelivery(action,id){
  try{
    const items=await services.sessionRequests({ids:[id]})
    const item=items.find(entry=>entry.requestId===id)
    if(!item||item.endedAt)return sessionNotice(tr('本次请求已结束，请刷新查看结果'))
    if(action==='redeliver'){
      if(!canRedeliver(item))return sessionNotice(tr('请核对当前回执'))
      return dialog(tr('重新唤醒原会话'),`<p>${tr('请先确认原会话尚未接收。将沿用同一请求 ID 重新投递领取指令。')}</p>`,tr('重新唤醒'),async()=>{
        try{
          const result=await services.nativeSessions({action:'redeliver',group:item.projectId,provider:item.provider,sessionId:id})
          await pollSessionRequests()
          finish(statusText(result.delivery?.warning)||deliveryLabel(result))
        }catch(error){fail(error.message||String(error))}
      })
    }
    if(action==='openDelivery')return await openComposerSession({session:item.session})
    if(action==='cancelDelivery'){
      await services.cancelSession({requestId:id})
      modal.close()
      return toast(tr('已取消协调投递'))
    }
    if(!item.delivery.instruction)return sessionNotice(tr('请等待投递准备完成'))
    await copyAgentText(tr('领取指令'),item.delivery.instruction)
  }catch(error){sessionNotice(error.message||String(error))}
}

function restoreReplies(replies){
  for(const [workflow,reply] of Object.entries(replies||{})){
    const turn=turns.get(workflow)
    if(!turn)turns.set(workflow,{reply})
    else if(!turn.pending&&turn.reply?.requestId!==reply.requestId)turn.reply=reply
  }
}

function composerBusy(){
  return [...turns.values()].some(turn=>turn.pending&&!turn.delivery||turn.preview&&turn.reviewRevision==null)
}

function updatePicker(){
  const {ids,preferred}=composerProviders()
  const options=ids.map(id=>new Option(providerNames[id]+tr(' · 新会话'),id))
  const main=active.mainAgent
  if(main)options.unshift(new Option([tr('总 Agent'),providerNames[main.provider],main.source==='desktop'?tr('桌面'):'CLI',main.sessionId.slice(0,8)].join(' · '),'main'))
  const previous=data.composerAgents?.[active.id]
  const defaults=[previous,main?'main':null,preferred]
  const current=defaults.find(value=>options.some(option=>option.value===value))
  if(!options.length)options.push(new Option(tr('请配置 Agent'),''))
  agentPicker.replaceChildren(...options)
  if(current)agentPicker.value=current
  $('agentChoice').querySelector('span').textContent=agentPicker.selectedOptions[0].textContent
  $('agentChoice').title=agentPicker.value==='main'?main.sessionId:agentPicker.selectedOptions[0].textContent
}

for(const [picker,shape] of [[agentPicker,'Sparkles'],[modePicker,'Workflow']]){
  picker.insertAdjacentHTML('beforebegin',icon(shape,15)+'<span></span>'+icon('ChevronDown',13))
}

function focusPrompt(){
  promptField.focus({preventScroll:true})
}

function resizePrompt(){
  promptField.style.height='auto'
  promptField.style.height=promptField.scrollHeight+'px'
  const blank=!promptField.value.trim()
  $('previewPrompt').disabled=blank||!agentPicker.value||!!turns.get(active?.id)?.pending
  $('retryMessage').disabled=$('forkMessage').disabled=blank||!agentPicker.value
  $('quickAdd').disabled=blank
}

function clearPreview(dismiss=true){
  const turn=turns.get(active?.id)
  if(turn){
    if(turn.reviewRevision!=null){
      if(!dismiss)return
      turn.reviewRevision=null
      services.dismissSessionPreview({requestId:turn.message.requestId}).catch(e=>toast(e.message))
    }
    turn.preview=null
    turn.error=''
  }
  hideProposal()
  if(active)showResponse()
}

function showResponse(){
  const turn=turns.get(active.id)||{}
  const {pending,reply,preview}=turn
  const item=pending&&turn.delivery
  const error=turn.delivery||turn.reviewRevision!=null||turn.key===promptKey&&turn.message?.agent===agentPicker.value?turn.error:''
  const canFork=!!error&&turn.forkParent&&turn.forkParent===active.mainAgent?.sessionId
  $('replyBar').hidden=!pending&&!reply&&!error
  const link=$('agentReply')
  link.hidden=!pending&&!reply
  link.disabled=!!pending
  link.title=item?[item.threadId,item.requestId,item.delivery.cli?.path,item.delivery.cli?.version,item.delivery.queueMessageId,statusText(item.delivery.warning),statusText(item.delivery.error)].filter(Boolean).join('\n'):reply?.text||''
  link.innerHTML=pending?icon('CircleDashed',14)+(item?deliveryLabel(item):tr('正在等待 Agent')):reply?
    (reply.forkedFrom?tr('分支会话回复'):tr('Agent 返回内容'))+ell(reply.text.trim().split(/\r?\n/)[0])+'↗':''
  link.onclick=()=>reply&&openComposerSession(reply)
  $('stopMessage').hidden=!pending
  $('stopMessage').textContent=item?tr('取消请求'):tr('停止')
  $('redeliverMessage').hidden=!canRedeliver(item)
  $('redeliverMessage').onclick=()=>item&&handleDelivery('redeliver',item.requestId)
  $('openOriginal').hidden=!item
  $('copyClaim').hidden=!item?.delivery?.instruction
  $('openOriginal').onclick=()=>item&&openComposerSession({session:item.session,text:deliveryLabel(item)})
  $('copyClaim').onclick=()=>item&&copyAgentText(tr('领取指令'),item.delivery.instruction)
  $('retryMessage').hidden=!error||!turn.message||!!pending||!!turn.delivery
  $('retryMessage').textContent=canFork?tr('重试原会话'):turn.message?.forkFrom?tr('重新创建分支'):tr('重试')
  $('forkMessage').hidden=!canFork
  $('promptError').textContent=error||statusText(item?.delivery?.error)||(item?.status==='reconcile'?tr('请在原会话核对本次请求的处理进度'):'')
  if(error&&turn.reviewRevision!=null){
    const label=turn.applyFailed?tr('应用失败 · '):tr('已收到提案，预览失败 · ')
    $('promptError').textContent=label+error
    const retry=document.createElement('button')
    retry.type='button'
    retry.className='link'
    retry.textContent=tr('重新预览')
    retry.onclick=()=>{
      turn.reviewRevision=-1
      pollSessionRequests()
    }
    $('promptError').append(retry)
  }
  $('review').hidden=$('applyPrompt').hidden=!preview
  $('applyPrompt').textContent=preview?.subflows?.length?tr('应用全部'):tr('应用')
  $('cancelPreview').hidden=!preview&&!(error&&turn.reviewRevision!=null)
  $('previewPrompt').hidden=!!preview||!!pending
  $('quickAdd').hidden=!!preview||!!pending||!!currentNode()||!!multi.size
  $('suggestions').hidden=!!preview||!currentNode()
  if(preview&&!previewFrames)showProposal(preview)
  if(!preview){
    $('review').replaceChildren()
    hideProposal()
  }
  resizePrompt()
}

function promptError(message){
  $('promptError').textContent=message
  focusPrompt()
}

function selectionInOrder(){
  return selection().sort((a,b)=>a.y-b.y||a.x-b.x)
}

function toggleSuggestion(instruction){
  const parts=promptField.value?promptField.value.split(/；|; /):[]
  const index=parts.indexOf(instruction)
  if(index<0)parts.push(instruction)
  else parts.splice(index,1)
  const next=parts.join(tr('；'))
  if(next.length>promptField.maxLength)return promptError(tr('指令过长，请缩短后再添加'))
  promptField.value=next
  promptField.dispatchEvent(new Event('input'))
  focusPrompt()
  const quoted=instruction.match(/[「“]([^」”]+)[」”]/)
  if(index<0&&quoted){
    const start=next.lastIndexOf(quoted[0])+1
    promptField.setSelectionRange(start,start+quoted[1].length)
  }
}

function markSuggestions(){
  const parts=promptField.value.split(/；|; /)
  for(const chip of $('suggestions').children){
    chip.setAttribute('aria-pressed',String(parts.includes(chip.title)))
  }
}

function suggestedInstructions(){
  const items=selectionInOrder()
  if(!multi.size){
    const prompts=[
      [tr('增加验收项'),tr('为所选任务增加验收项「单元测试」')],
      [tr('修改名称'),tr('将所选任务重命名为「新名称」')],
      [tr('添加后续任务'),tr('在所选节点后添加「联调验收」')]
    ]
    if(!items[0].unconfigured&&scope(items[0]).length)prompts.push([tr('平行方案'),tr('基于当前方案新增一个平行方案「新方案」')])
    return prompts
  }
  const edges=active.edges.filter(([a,b])=>multi.has(a)&&multi.has(b))
  const serial=edges.length===items.length-1&&items.slice(1).every((node,i)=>
    edges.some(([a,b])=>a===items[i].id&&b===node.id))
  const prompts=[]
  if(edges.length)prompts.push([tr('改为并行'),tr('将选中的节点改为并行执行')])
  if(!serial)prompts.push([tr('改为串行'),tr('按画布从上到下、从左到右串行执行')])
  for(const check of ['截图对比','人工确认','单元测试','编译检查']){
    if(items.some(n=>!n.checks.includes(check)))prompts.push([tr('增加')+checkName(check),tr('给选中节点增加')+checkName(check)])
  }
  prompts.push([tr('添加前缀'),tr('给节点添加前缀「笔记」')])
  return prompts
}

function suggestPrompts(){
  const prompts=suggestedInstructions()
  $('suggestions').replaceChildren(...prompts.map(([label,instruction])=>{
    const chip=document.createElement('button')
    chip.type='button'
    chip.textContent=label
    chip.title=instruction
    chip.onclick=()=>toggleSuggestion(instruction)
    return chip
  }))
  markSuggestions()
}

function prepareDiagramPrompt(node,index,kind){
  if(turns.get(active.id)?.pending||previewFrames)return toast(tr('请先处理当前 Agent 回复'))
  if(!agentPicker.value)return toast(tr('请先在项目组中配置 Agent'))
  focused=index
  modePicker.value='edit'
  syncComposer()
  const instruction=tr('为方案 {0}「{1}」生成一张{2}，作为当前方案的图示。',planLetter(node,index),planTitle(node.plans[index]),diagramKinds[kind])
  if(!promptField.value.includes(instruction)){
    const text=promptField.value.trim()
    const next=text?text+'\n'+instruction:instruction
    if(next.length>promptField.maxLength)return promptError(tr('指令过长，请缩短后再添加'))
    promptField.value=next
    promptField.dispatchEvent(new Event('input'))
  }
  focusPrompt()
  promptField.setSelectionRange(promptField.value.length,promptField.value.length)
}

function promptMode(){
  return multi.size?'local':currentNode()?modePicker.value:'add'
}

function syncComposer(){
  const node=currentNode()
  const local=multi.size>0
  const canPlan=node&&!node.unconfigured&&scope(node).length>0
  modePicker.options[1].disabled=!canPlan
  if(node&&!canPlan&&modePicker.value==='plan')modePicker.value='tasks'
  const mode=promptMode()
  const target=local?[...multi].sort().join(','):node?.id
  const plan=mode==='edit'&&node?node.plans[planIndex(node)]?.id:null
  const key=[active.id,mode,target].join(':')+(plan?':'+plan:'')
  if(promptKey!==key){
    promptKey=key
    promptField.value=promptDrafts.get(key)||''
  }
  updatePicker()
  $('modeChoice').hidden=!node||local
  $('modeChoice').querySelector('span').textContent=modePicker.selectedOptions[0].textContent
  $('fixedMode').hidden=!!node&&!local
  $('fixedMode').textContent=local?tr('局部修改'):tr('独立任务')
  $('submitLabel').textContent=tr('发送')
  $('previewPrompt').title=tr('回车发送给 Agent，Shift + 回车换行')
  const label=!node?active.name:local?tr('已选 ')+multi.size+tr(' 个节点'):nodeLabel(node)
  const contextLabel=$('promptScope')
  contextLabel.title=local?selection().map(nodeLabel).join(tr('、')):label
  contextLabel.innerHTML=icon(!node?'Workflow':local?'BoxSelect':node.icon,14)+ell(label)
  if(node){
    const exit=document.createElement('button')
    exit.type='button'
    exit.title=local?tr('退出多选'):tr('取消选择，添加独立任务')
    exit.setAttribute('aria-label',exit.title)
    exit.innerHTML=icon('X',13)
    exit.onclick=()=>{
      chooseNode(local?selected:null)
      focusPrompt()
    }
    contextLabel.append(exit)
  }
  promptField.placeholder={
    tasks:tr('描述后续任务或向 Agent 提问…'),
    plan:tr('描述新方案的改动…'),
    edit:tr('描述要对当前任务做的修改…'),
    local:tr('描述要对选中节点做的修改…'),
    add:tr('输入需求或向 Agent 提问…')
  }[mode]
  if(node)suggestPrompts()
  showResponse()
}

agentPicker.addEventListener('change',()=>{
  data.composerAgents={...data.composerAgents,[active.id]:agentPicker.value}
  save()
  syncComposer()
  focusPrompt()
})
modePicker.addEventListener('change',()=>{
  syncComposer()
  focusPrompt()
})
promptField.addEventListener('input',()=>{
  markSuggestions()
  if(promptField.value)promptDrafts.set(promptKey,promptField.value)
  else promptDrafts.delete(promptKey)
  resizePrompt()
})
$('cancelPreview').onclick=()=>{
  clearPreview()
  focusPrompt()
}
composer.addEventListener('keydown',event=>{
  if(event.isComposing||event.keyCode===229||event.target!==promptField)return
  if(event.key==='Escape'){
    event.stopPropagation()
    if($('review').hidden&&!$('promptError').textContent)promptField.blur()
    else{
      clearPreview()
      focusPrompt()
    }
  }
  if(event.key!=='Enter'||event.shiftKey)return
  event.preventDefault()
  if(event.repeat)return
  if(!$('review').hidden){
    if(event.metaKey||event.ctrlKey)$('applyPrompt').click()
  }else $('previewPrompt').click()
})

$('applyPrompt').onclick=applyProposal
$('stopMessage').onclick=async()=>{
  const turn=turns.get(active.id)
  if(!turn?.pending)return
  const {workflow,requestId}=turn.message
  try{
    if(turn.dispatched&&!await services.cancelMessage({workflow,requestId}))return
    if(turns.get(workflow)===turn&&turn.pending){
      turns.set(workflow,{reply:turn.reply})
      if(active?.id===workflow)showResponse()
    }
  }catch(error){toast(error.message||String(error))}
}

$('retryMessage').onclick=()=>{
  const turn=turns.get(active.id)
  if(turn?.error)submitPrompt(turn.message.forkFrom)
}
$('forkMessage').onclick=()=>{
  const parent=turns.get(active.id)?.forkParent
  if(parent&&parent===active.mainAgent?.sessionId&&agentPicker.value==='main')submitPrompt(parent)
}

async function sendToAgent(message,key){
  const {workflow,requestId}=message
  const main=message.agent==='main'?active.mainAgent:null
  const turn={message,key,pending:true,reply:turns.get(workflow)?.reply}
  turns.set(workflow,turn)
  showResponse()
  const current=()=>turns.get(workflow)===turn
  try{
    if(!await save())throw storage.error
    if(!current())return
    turn.dispatched=true
    message.revision=storage.revision
    const result=await services.sendMessage({message})
    if(!current())return
    if(result.requestId!==requestId||result.workflow!==workflow)throw Error(tr('收到的回复与当前请求不符'))
    if(result.responseMode==='skill'||result.transport==='queue'){
      turn.delivery=result
      clearSentDraft(turn)
      if(!result.endedAt)return
    }
    await receiveAnswer(turn,result.result||result)
  }catch(error){
    turn.error=error.message||String(error)
    if(error.code==='session_busy'&&main?.provider==='codex'&&!message.forkFrom){
      turn.forkParent=main.sessionId
    }
  }finally{
    turn.pending=!!turn.delivery&&!turn.delivery.endedAt
    if(current()&&active?.id===workflow)showResponse()
  }
}

composer.addEventListener('submit',event=>{
  event.preventDefault()
  submitPrompt()
})

function submitPrompt(forkFrom){
  if(!$('review').hidden||drag||storage.busy||turns.get(active.id)?.pending)return
  const text=promptField.value
  if(!text.trim()||!agentPicker.value)return
  const node=currentNode()
  const plan=node&&!multi.size?node.plans[planIndex(node)]?.id:null
  promptDrafts.set(promptKey,text)
  sendToAgent({requestId:uid(),workflow:active.id,locale:appLocale,agent:agentPicker.value,text,forkFrom,
    selection:selectionInOrder().map(n=>n.id),mode:promptMode(),plan,
    targets:scope(multi.size?null:node).map(i=>active.platforms[i])},promptKey)
}

$('quickAdd').onclick=()=>{
  if(currentNode()||multi.size||drag||previewFrames)return
  const description=promptField.value.trim()
  const names=description.split(/[,，;；。→、\n]+/).map(t=>t.trim()).filter(Boolean)
  if(!names.length)return promptError(tr('请填写任务名称'))
  if(names.length>12||names.some(s=>s.length>72))return promptError(tr('快速添加支持 12 个任务，每个名称最多 72 字'))
  const {nodes,edges}=taskChain(flowCategory(active).id==='technical',names)
  addIndependentTasks(nodes,edges,description)
}

function addIndependentTasks(nodes,edges,description){
  const existing=frames.size?bounds([...frames.values()]):null
  const x=existing?existing.x+existing.w+columnGap:0
  const y=existing?existing.y:0
  nodes.forEach((node,index)=>{
    node.x=x
    node.y=y+index*rowPitch
  })
  checkpoint()
  active.nodes.push(...nodes)
  active.edges.push(...edges)
  record(tr('添加 ')+nodes.length+tr(' 个任务'),description)
  promptDrafts.delete(promptKey)
  promptField.value=''
  render(true)
  revealNode(nodes[0].id)
  focusPrompt()
  toast(tr('已添加 ')+nodes.length+tr(' 个任务'))
}
