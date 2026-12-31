'use strict'

const runNames=localizedLabels({
  recovery:'自主恢复',recovery_requested:'请求恢复建议',recovery_stopped:'恢复已停止',
  assistance_resumed:'恢复后台',assistance:'权限协助',checkpoint:'开发检查点',assistance_received:'总 Agent 签收',assistance_delivery:'审批投递',assistance_result:'协助结果',
  waiting:'等待子工作流验收',integrating:'开始父级集成',replanned:'已调整后续任务',split:'已拆分子工作流',
  delegated:'已委派',notified:'已发送消息',coordinated:'Agent 协调结果',git_interrupted:'Git 集成中断',
  implemented:'开发已交付',checks_failed:'验收未通过，已安排返工',auto_paused:'自动生效暂停',
  workspace:'隔离工作区',rollback:'方案回退',process:'进程启动',agent_log:'执行日志',dispatch:'执行分配',session:'会话登记',queued:'待领取',claimed:'执行中',review:'待验收',accepted:'验收通过',rejected:'已退回',
  stale:'输入已变更',cancelled:'已取消',failed:'执行失败',failure_notice:'总会话失败通知',
  heartbeat:'续租',handoff:'已交接',released:'已退回待领取队列',delivered:'Agent 已接手',
  advanced:'已创建下一项',paused:'调度暂停',
  environment:'环境检查',task_notice:'任务通知',blocked:'已阻塞',unblocked:'已解除阻塞',progress:'执行进度',workflow_paused:'工作流已暂停',
  resumed:'已恢复调度',retried:'已重新发起',code_linked:'已关联关键代码',
  workspace_removed:'已回收工作树',workspace_retained:'已保留工作树',workspace_restored:'已重建验收工作区'
})
const runCache=new Map()
const openRuns=new Map()
const latestRuns=new Map()
const runSlot=run=>[run.workflow,run.node,run.platform].join('/')
let runSequence=null
const openRun=r=>['queued','claimed','review','blocked','waiting'].includes(r.status)
function activeDelegation(run){
  return run.phase==='verify'?null:run.delegation
}
function inactiveParent(delegation){
  if(!delegation?.parentRun)return false
  const parent=runCache.get(delegation.parentRun)
  return parent?parent.generation!==delegation.parentGeneration||parent.status!=='claimed'||parent.leaseUntil*1000<=Date.now():delegation.parentInactive
}
function expiredRun(run){
  const assignment=activeDelegation(run)
  return run.status==='claimed'&&(run.leaseUntil*1000<=Date.now()||Boolean(assignment?.reporter&&inactiveParent(assignment)))
}
function runAgent(run){
  return agentName(activeDelegation(run)?.agent||run.agent||run.execution?.agent||run.preferredAgent)
}
function delegationSummary(assignment){
  const source=assignment.source==='native'?tr('原生子代理'):tr('独立 Agent')
  const parent=assignment.parent==='main'?tr('总 Agent'):assignment.parent
  const parts=[source,tr('上级 ')+parent]
  if(assignment.reporter)parts.push(tr('由')+parent+tr('代报'))
  if(assignment.capabilities?.length)parts.push(assignment.capabilities.join(tr('、')))
  return parts.join(' · ')
}
function runLabel(run){
  const recovery=run.progress?.recovery
  if(run.status==='claimed'&&!expiredRun(run)&&recovery&&
      (!liveAssistance(run)||run.assistance.status==='assisting'&&recovery.requestId===run.assistance.requestId)){
    const label=recoveryLabels[recovery.stage]
    if(label)return recovery.round?label+' · '+recovery.round+'/'+recovery.limit:label
  }
  if(liveAssistance(run))return assistanceLabel(run.assistance)
  const label=runStateLabel(run)
  if(run.failureKind==='environment')return tr('环境阻塞')
  if(run.failureKind==='verification'&&run.phase!=='verify')return tr('验收失败')
  if(run.status==='failed')return ({verify:tr('独立验收失败'),repair:tr('返工失败'),develop:tr('开发失败')})[run.phase]||label
  if(!['queued','claimed','blocked'].includes(run.status))return label
  if(run.phase==='verify'&&run.integrationRound)return tr('集成复验 ')+run.integrationRound+' · '+label
  if(run.phase==='verify')return (run.repairs?tr('复验'):tr('独立验收'))+' · '+label
  if(run.phase==='repair')return tr('返工 ')+run.repairs+' · '+label
  return label
}
const recoveryLabels=localizedLabels({
  diagnosing:'正在诊断',recovering:'正在恢复',retesting:'正在补测',coordinating:'等待总 Agent 恢复建议',stopped:'恢复已停止'
})
function runStateLabel(run){
  if(run.workflowPaused&&(run.status==='queued'||expiredRun(run)))return tr('调度暂停')
  const assignment=activeDelegation(run)
  if(assignment?.reporter&&inactiveParent(assignment)&&['queued','claimed'].includes(run.status))return tr('等待重新委派')
  if(assignment?.mode==='cli'&&expiredRun(run))return tr('等待重新委派')
  if(expiredRun(run))return tr('可重新领取')
  if(run.pendingListener)return tr('待 Agent 接手')
  if(run.status==='queued'&&run.execution){
    return {pending:run.instanceId?tr('排队中'):tr('正在分配'),native:tr('待原生委派'),manual:tr('待手动接手'),listener:tr('等待监听器')}[run.execution.mode]||tr('待领取')
  }
  return run.status==='queued'&&run.handoff?tr('待接手'):runNames[run.status]
}
const runPlatform=r=>targetName(r.platform)
function flowRuns(node){
  return [...runCache.values()].filter(r=>r.workflow===active.id&&(!node||r.node===node.id))
    .sort((a,b)=>b.startSequence-a.startSequence)
}
function currentRun(node,i){
  return openRuns.get([active.id,node.id,platformIds()[i]].join('/'))
}
function currentFailures(){
  const flows=new Map(data.flows.filter(flow=>!flow.archivedAt).map(flow=>[flow.id,flow]))
  return [...latestRuns.values()].filter(run=>{
    if(run.status!=='failed')return false
    const flow=flows.get(run.workflow)
    return flow?.platforms.includes(run.platform)&&flow.nodes.some(node=>
      node.id===run.node&&node.plans.some(plan=>plan.id===run.plan))
  }).sort((a,b)=>b.startSequence-a.startSequence)
}
function updateFailureCount(){
  const assistance=$('assistanceList')
  if(assistance){
    const count=pendingAssistance().length
    assistance.hidden=!count
    assistance.innerHTML=icon('Clock3',15)+count+tr(' 项权限协助')
  }
  const entry=$('runFailures')
  if(!entry)return
  const count=currentFailures().length
  entry.hidden=!count
  const blocked=currentFailures().filter(r=>r.failureKind==='environment').length
  entry.innerHTML=icon('CircleAlert',15)+[blocked&&blocked+tr(' 项环境阻塞'),count>blocked&&(count-blocked)+tr(' 项失败')].filter(Boolean).join(' · ')
  entry.title=tr('查看当前项目组的失败任务')
}
const failureReason=run=>run.result?.verification?.summary||run.result?.summary||statusText(run.execution?.dispatchError)||tr('查看执行日志')
function failureNote(run,global){
  const flow=data.flows.find(flow=>flow.id===run.workflow)
  const title=global?[flow.name,run.nodeName].join(' · '):run.planTitle
  return `<section class="failure-note col">
    <div class="between">${ell(title)}${tag(runPlatform(run)+' · '+runLabel(run),'danger')}</div>
    <p>${escapeHTML(failureReason(run))}</p>
    ${run.result?.verification?.next||run.result?.next?`<small>${tr('下一步')}　${escapeHTML(run.result?.verification?.next||run.result.next)}</small>`:''}
    <div class="row">${button('failureDetails',tr('查看详情'),'link',run.run)}
    ${run.workflowPaused?'':button('retryFailed',tr('重试任务'),'link',run.run)}</div>
  </section>`
}
function nodeFailures(node){
  return scope(node).map(i=>latestRuns.get([active.id,node.id,platformIds()[i]].join('/')))
    .filter(run=>run?.status==='failed'&&node.plans.some(plan=>plan.id===run.plan))
    .map(run=>failureNote(run,false)).join('')
}
function showFailures(){
  dialog(tr('项目组失败任务'),`<div id="failure-list" class="col">${currentFailures().map(run=>failureNote(run,true)).join('')}</div>`)
}
function retryFailed(id){
  const run=runCache.get(id)
  if(!run||latestRuns.get(runSlot(run))!==run||run.status!=='failed')return sessionNotice(tr('运行已更新，请刷新记录'))
  const main=data.flows.find(flow=>flow.id===run.workflow)?.mainAgent
  const canSwitch=run.phase==='develop'&&!run.instanceId&&main?.source==='desktop'&&main.provider!=='custom'
  dialog(tr('重试任务'),`<h3>${escapeHTML(run.nodeName)} · ${escapeHTML(runPlatform(run))}</h3>
    <p>${escapeHTML(failureReason(run))}</p>
    <p class="note">${tr('沿用原方案和失败原因。隔离任务按节点设置和项目组默认值决定联网权限。')}</p>
    ${canSwitch?`<label class="check"><input type="checkbox" name="useMain">${tr('交给总 Agent 原会话接手 ·')} ${escapeHTML(providerNames[main.provider])}</label>`:''}
    ${run.canResumeWorkspace?field(tr('Git 工作区'),`<select name="workspace"><option value="new">${tr('全新工作区，回收旧工作区')}</option><option value="resume">${tr('沿用原工作区，保留修改和依赖')}</option></select>`):''}
    ${run.workspaceRemoved?`<p class="note">${tr('原工作区已回收，本次将使用全新工作区。')}</p>`:''}
    ${field(tr('补充执行指令'),'<textarea name="note" rows="3" maxlength="1000"></textarea>')}`,
    tr('重试任务'),form=>locked(async()=>{
      const result=await services.retryRun({project:data.groupId,requestId:uid(),run:id,instruction:form.get('note').trim(),reuseWorkspace:form.get('workspace')==='resume',mainSession:form.has('useMain')?main.sessionId:null})
      await syncRuns()
      finish(result.dispatchError||tr('已发起重试'))
      if(runCache.has(result.run))openSwarmRun(result.run)
    }))
}
function cardAgent(node,plan){
  const assigned=scope(node).map(i=>currentRun(node,i)).filter(r=>r&&(!plan||r.plan===plan.id))
  return [...new Set(assigned.map(runAgent))].join(' / ')||plan?.agent||node.agent
}
function displayState(node,i,index){
  const run=currentRun(node,i)
  if(!run||(index!=null&&node.plans[index]?.id!==run.plan)){
    const plan=node.plans[index??node.live[i]]
    const latest=latestRuns.get([active.id,node.id,platformIds()[i]].join('/'))
    if(latest?.status==='failed'&&latest.plan===plan?.id)return latest.failureKind==='environment'?'environment':'failed'
    const child=plan&&subflowOf(node,plan)
    if(child){
      const {states,complete}=subflowProgress(child)
      if(states.includes('blocked'))return 'blocked'
      if(states.includes('wip'))return 'wip'
      if(!complete)return 'waiting'
    }
    return index!=null&&index!==node.live[i]?'ready':node.states[i]
  }
  if(liveAssistance(run))return run.assistance.status==='assisting'?'assisting':'permission'
  if(run.status==='review')return 'verify'
  if(run.status==='waiting')return 'waiting'
  if(run.status==='blocked'||run.workflowPaused&&(run.status==='queued'||expiredRun(run)))return 'blocked'
  return run.status==='queued'||run.pendingListener||expiredRun(run)?'queued':'wip'
}

// Keep transient execution state separate from snapshots and undo history.
async function syncRuns(){
  const initial=runSequence===null
  const update=await services.runUpdates({after:runSequence})
  if(!update||update.sequence<=runSequence&&runSequence!==null)return false
  runSequence=update.sequence
  let changed=false
  const failures=[]
  const decisions=[]
  for(const run of update.runs){
    const previous=runCache.get(run.run)
    if(!initial&&run.status==='failed'&&previous?.status!=='failed')failures.push(run)
    const visible=active&&(run.workflow===active.id||data.flows.some(flow=>flow.id===run.workflow&&flow.parent?.workflow===active.id))
    if(!initial&&!macDesktop&&waitingForUser(run)&&
      (run.assistance.requestId!==previous?.assistance?.requestId||run.assistance.status!==previous?.assistance?.status))decisions.push(run)
    if(visible&&(JSON.stringify(previous?.assistance)!==JSON.stringify(run.assistance)||previous?.status!==run.status||previous?.failureNotice?.status!==run.failureNotice?.status||
      previous?.autoPending!==run.autoPending||previous?.taskNotice?.requestId!==run.taskNotice?.requestId||
      previous?.taskNotice?.status!==run.taskNotice?.status||previous?.taskNotice?.warning!==run.taskNotice?.warning||
      previous?.failureNotice?.warning!==run.failureNotice?.warning||previous?.generation!==run.generation||previous?.phase!==run.phase||
      previous?.delegation?.id!==run.delegation?.id||
      previous?.execution?.mode!==run.execution?.mode||previous?.execution?.agent!==run.execution?.agent||previous?.pendingListener!==run.pendingListener||previous?.workflowPaused!==run.workflowPaused||previous?.blockReason!==run.blockReason||
      previous?.progress?.summary!==run.progress?.summary||previous?.progress?.percent!==run.progress?.percent||
      JSON.stringify(previous?.progress?.recovery)!==JSON.stringify(run.progress?.recovery)))changed=true
    runCache.set(run.run,run)
  }
  openRuns.clear()
  latestRuns.clear()
  for(const run of runCache.values()){
    const key=runSlot(run)
    if(openRun(run))openRuns.set(key,run)
    const latest=latestRuns.get(key)
    if(!latest||latest.startSequence<run.startSequence)latestRuns.set(key,run)
  }
  updateFailureCount()
  const fresh=failures.filter(run=>latestRuns.get(runSlot(run))===run)
  if(decisions.length&&!fresh.length){
    const first=decisions[0]
    toast(decisions.length===1?first.nodeName+' · '+assistanceLabel(first.assistance):tr('{0} 项权限协助需要你处理',decisions.length))
  }
  if(fresh.length){
    const first=fresh[0]
    toast(fresh.length===1?`${first.nodeName} · ${runLabel(first)}，${failureReason(first).slice(0,88)}`:`${fresh.length} ${tr('项任务失败，点击顶部查看详情')}`)
  }
  if(changed)pendingRunDraw=true
  return changed
}

let recoveringRuns=false
async function recoverRuns(startup){
  if(recoveringRuns)return
  recoveringRuns=true
  try{
    const results=await services.recoverRuns({startup})
    if(results.some(item=>!item.waitingFor&&!item.wakePid&&!['failure','notice'].includes(item.kind))){
      const failed=results.find(item=>item.dispatchError)
      toast(failed?.dispatchError||tr('已恢复任务调度'))
      await pollRuns()
    }
  }catch(error){toast(error.message||tr('恢复任务调度失败'))}
  finally{recoveringRuns=false}
}

let pendingRunDraw=false
function canDrawRuns(){
  return storage.ready&&!storage.busy&&!storage.writing&&!modal.open&&!drag&&!editingField&&
    !document.activeElement?.matches('input,textarea,select,[contenteditable]')&&canvasMenu.hidden
}
async function pollRuns(){
  if(modal.open&&$('swarm-panel'))return refreshSwarm($('swarm-panel'))
  const detail=modal.open&&$('run-detail')
  if(!storage.ready)return
  try{
    const changed=await syncRuns()
    if(modal.open)refreshAssistanceDialog()
    const list=modal.open&&$('failure-list')
    if(list){
      const markup=currentFailures().map(run=>failureNote(run,true)).join('')||`<p>${tr('当前没有失败任务')}</p>`
      if(list.markup!==markup){list.innerHTML=markup;list.markup=markup}
    }
    for(const r of runCache.values()){
      if(r.assistance&&!liveAssistance(r)){
        delete r.assistance
        updateFailureCount()
        pendingRunDraw=true
      }
      if(r.workflow===active?.id&&r.expired!==expiredRun(r)){
        r.expired=expiredRun(r)
        pendingRunDraw=true
      }
    }
    if(changed&&modal.open&&$('run-history'))$('run-history').innerHTML=runHistory()
    if(detail&&detail.isConnected&&modal.open){
      const run=runCache.get(detail.dataset.run)
      if(run&&(String(run.sequence)!==detail.dataset.sequence||detail.dataset.label!==runLabel(run)))await runDetails(run,detail)
      return
    }
    if(!pendingRunDraw||!active||!canDrawRuns())return
    pendingRunDraw=false
    const scroll=$('inspector').querySelector('.scroll')?.scrollTop||0
    draw()
    if(!$('draftForm')){
      inspect()
      const panel=$('inspector').querySelector('.scroll')
      if(panel)panel.scrollTop=scroll
    }
  }catch(error){toast(error.message||tr('刷新任务失败'))}
}

async function executionOptions(node,work,menu=false){
  if(!work.length)return null
  const flow=active, selection=selected, filter=platform, form=modal.querySelector('form')
  if(!await save())return null
  const revision=storage.revision
  const valid=()=>flow===active&&selection===selected&&filter===platform&&revision===storage.revision&&
    !storage.busy&&!storage.writing&&modal.querySelector('form')===form
  if(!valid())return null
  try{
    const result=await services.executionOptions({
      workflow:flow.id,revision,node:node?.id??null,platforms:work.map(i=>platformIds()[i])
    })
    if(!valid())return null
    if(result.paused||result.archived){
      if(!menu)toast(result.paused?tr('工作流已暂停，')+(result.pauseReason||tr('请先恢复调度')):tr('工作流已归档'))
      return null
    }
    const choices=items=>(items||[]).map(item=>{
      const node=getNode(item.node)
      const index=node?.plans.findIndex(plan=>plan.id===item.plan)
      const i=platformIds().indexOf(item.platform)
      if(!node||index<0||i<0)throw Error(tr('草稿已变化，请刷新后重试'))
      return {node,index,i,preferredAgent:item.preferredAgent,candidate:item.candidate}
    })
    return {ready:choices(result.ready),suggested:choices(result.suggested),actions:choices(result.actions),complete:result.complete}
  }catch(error){
    if(valid())toast(error.message||tr('读取可执行任务失败'))
    return null
  }
}

async function showNodeRun(id,review=false,work){
  const node=getNode(id)
  work??=scope(node)
  if(review)return showReviews(node,work)
  const options=await executionOptions(node,work)
  if(!options)return
  const ready=options.ready.filter(item=>item.node===node)
  if(!ready.length)return toast(tr('该节点当前无法执行，请查看执行记录和上游状态'))
  confirmTasks(ready)
}

async function showRun(){
  if(!active.nodes.length)return toast(tr('请先添加任务再运行工作流'))
  const work=scope()
  if(!work.length)return toast(tr('请选择需要执行的开发平台'))
  const options=await executionOptions(currentNode(),work)
  if(!options)return
  const {blocked,notice}=configurationStatus()
  if(!options.suggested.length){
    const running=flowRuns().filter(r=>openRun(r)&&work.includes(platformIds().indexOf(r.platform)))
    if(running.length)return dialog(tr('当前任务'),running.map(runCard).join(''))
    if(blocked.size)return dialog(tr('等待节点配置'),notice)
    const waiting=waitingSubflows()
    if(waiting)return dialog(tr('等待子工作流'),waiting)
    return toast(options.complete?tr('所选平台的当前方案已完成'):tr('当前没有就绪节点，请检查执行记录和上游状态'))
  }
  confirmTasks(options.suggested,true,notice)
}

function candidatePlatforms(node,plan){
  return scope(node).filter(i=>(plan.draft?plan.targets:plan.pendingTargets||[]).includes(i))
}
async function runCandidate(node,index){
  const plan=node.plans[index]
  if(plan.unconfigured)return openPlanDraft(node,index)
  if(waitForConfiguration(node))return
  const work=candidatePlatforms(node,plan)
  const options=await executionOptions(node,work)
  if(!options)return
  const choices=options.actions.filter(item=>item.index===index&&item.candidate)
  if(choices.length)return confirmTasks(choices)
  const running=flowRuns(node).filter(r=>openRun(r)&&work.includes(platformIds().indexOf(r.platform)))
  if(running.length)return dialog(tr('当前任务'),running.map(runCard).join(''))
  toast(tr('请先完成目标平台的上游任务'))
}

function confirmTasks(choices,workflow=false,notice=''){
  const advance=workflow&&active.mode!==0
  const swarm=active.enhancement==='swarm'
  const rows=choices.map(({node,index,i,preferredAgent},choice)=>{
    const plan=node.plans[index]
    return `<label class="box col run-choice">
      <span class="check"><input type="checkbox" name="target" value="${choice}" checked>
        <b>${platformName(i)} · ${escapeHTML(node.name)}</b></span>
      <span>${tr('方案')} ${planLetter(node,index)} · ${escapeHTML(plan.title)}</span>
      <span class="muted small">${escapeHTML(preferredAgent)} · ${escapeHTML(node.checks.map(checkName).join(tr('、')))}</span>
      <span class="small">${escapeHTML(acceptanceLabel(node))}${(node.worktreeMode??active.worktreeMode)==='shared'?' · '+tr('同仓串行共享'):''}</span>
    </label>`
  }).join('')
  const custom=advance&&active.nodes.some(node=>node.targetRoles)
  const waiting=custom?scope().filter(i=>!choices.some(task=>task.i===i)&&
    active.nodes.some(n=>!n.unconfigured&&nodeRole(n,i)==='开发'&&n.states[i]!=='done'&&!currentRun(n,i))):[]
  const later=waiting.length?`<section class="col"><h3>${tr('依赖满足后继续执行')}</h3>
    <div class="row target-list">${waiting.map(i=>`<label class="check"><input type="checkbox" name="later" value="${i}" checked>${platformName(i)}</label>`).join('')}</div></section>`:''
  const description=advance?tr('验收通过后继续调度所选平台的就绪节点。'):tr('验收后停止。')
  const integration=choices.some(({node,index})=>subflowOf(node,node.plans[index]))
  if(integration)notice+=swarm&&advance?`<p class="note">${tr('自动启动所选平台的就绪子任务。子工作流全部通过后，父任务进入集成验收。')}</p>`:`<p class="note">${tr('包含子工作流的任务将汇总已验收的结果，并执行父任务的集成验收。')}</p>`
  if(active.parent&&projectConfig.bindings.some(binding=>binding.repository)){
    notice+=swarm?`<p class="note">${tr('Git 子任务通过后合入父方案的临时分支。根任务验收通过后应用到本地目标分支。')}</p>`:
      `<p class="note">${tr('普通 Git 子任务通过后应用到本地目标分支。含临时分支的子图将逐级集成。')}</p>`
  }
  dialog(workflow?tr('运行工作流'):tr('执行此节点'),`<div class="row">${tag(modes[active.mode]+tr('模式'),'on')}${tag(tr('当前草稿'))}</div>
    ${swarm?`<p class="note">Swarm · ${sourcePolicies[effectiveSourcePolicy(active)]} ${tr('· 总并发')} ${active.maxConcurrency??projectConfig.maxConcurrency} ${tr('· 同一提供商')} ${active.maxPerProvider??projectConfig.maxPerProvider}</p>`:''}
    ${notice}${rows}${later}${executionFields(null,swarm&&advance,!workflow)}<p class="note">${tr('按当前草稿创建所选任务。')}${description}</p>`,
    tr('创建任务'),form=>{
      const chosen=form.getAll('target').map(Number)
      const selectedTasks=choices.filter((_,index)=>chosen.includes(index))
      if(!selectedTasks.length)return fail(tr('请选择需要执行的任务'))
      const execution=readExecution(form)
      if(execution?.mode==='human'&&selectedTasks.length!==1)return fail(tr('人工开发请每次选择一个平台的一项任务'))
      const platforms=new Set([...selectedTasks.map(task=>task.i),...form.getAll('later').map(Number)])
      const allowed=custom?[...platforms].map(i=>platformIds()[i]):[]
      if(execution)enqueueTasks(selectedTasks,workflow,'',false,execution,allowed)
    })
}

function enqueueTasks(tasks,workflow,instruction,rerun,execution,workflowPlatforms=[]){
  const requestId=uid()
  const human=execution?.mode==='human'
  if(human)execution={mode:'manual',sessionPolicy:'smart'}
  const targets=tasks.map(({node,index,i})=>({node:node.id,plan:node.plans[index].id,platform:platformIds()[i]}))
  locked(async()=>{
    const start={workflow:active.id,draft:true,revision:storage.revision,scope:workflow?'workflow':'single',targets,instruction,rerun,execution,workflowPlatforms}
    const created=await services.startRuns({requestId,start})
    await syncRuns()
    multi.clear()
    selected=tasks[0].node.id
    focused=tasks[0].index
    tab=2
    hiddenInfo=false
    finish(executionMessage(created))
    revealNode(selected)
    if(human){
      const run=runCache.get(created[0].run)
      if(canClaimTask(run))await takeTask(run)
    }
  })
}

function fileList(files,statuses=[]){
  const kinds={added:tr('新增'),modified:tr('修改'),deleted:tr('删除'),renamed:tr('改名'),typeChanged:tr('类型变更')}
  return (files||[]).map((file,i)=>{
    const ranges=[file.oldLines?tr('原 L')+file.oldLines:'',file.lines?'L'+file.lines:''].filter(Boolean).join(' → ')
    const path=[file.oldPath,file.path].filter(Boolean).join(' → ')
    const label=[kinds[file.kind],file.binary?tr('二进制'):'',path].filter(Boolean).join(' · ')
    const status=statuses[i]
    const symbol=status?.linked
      ? `<span class="green" title="${tr('已关联')}" role="img" aria-label="${tr('已关联')}">${icon('Link2',14)}</span>`
      : icon('FileCode2',14)
    const badge=status?.label?' '+tag(status.label,status.style):''
    return `<div class="run-file">${symbol}<span>${escapeHTML(label)} <b>${escapeHTML(ranges)}</b>${badge}</span></div>`
  }).join('')
}

function reportFiles(files,repositories,statuses=[]){
  if(!Array.isArray(files)||!Array.isArray(repositories)||repositories.length<2)return fileList(files,statuses)
  const groups=new Map()
  files.forEach((file,index)=>{
    const root=file.repository
    if(!groups.has(root))groups.set(root,{files:[],statuses:[]})
    const group=groups.get(root)
    group.files.push(file)
    group.statuses.push(statuses[index])
  })
  return [...groups].map(([root,group])=>{
    const repo=repositories.find(item=>item?.repository===root)
    const commit=String(repo?.commit||repo?.new||'')
    const revision=[repo?.branch,commit.slice(0,10)].filter(Boolean).join(' · ')
    return `<div class="col repository-files">
      <b class="ell" title="${escapeHTML(root)}">${escapeHTML(typeof root==='string'?reportName(root):tr('其他工程'))}</b>
      ${revision?`<small class="muted">${escapeHTML(revision)}</small>`:''}
      ${fileList(group.files,group.statuses)}
    </div>`
  }).join('')
}
function gitPanel(repositories){
  if(!Array.isArray(repositories))return ''
  return repositories.filter(repo=>repo&&typeof (repo.old||repo.base)==='string'&&
    typeof (repo.new||repo.commit)==='string').map(repo=>{
    const old=repo.old||repo.base
    const next=repo.new||repo.commit
    const diff=repo.diff?.split('\n').map(line=>{
      const kind=line.startsWith('+')?'green':line.startsWith('-')?'danger':''
      return `<span class="${kind}">${escapeHTML(line)}</span>`
    }).join('\n')
    const applied=repo.old&&repo.diff==null&&old!==next
    const staged=repo.stage||repo.staged
    const status=applied?(staged?tr('已合入父级'):tr('已应用')):repo.recheck?tr('需复验'):old===next?tr('无代码变更'):repo.old?(staged?tr('父级集成'):tr('本地目标')):tr('隔离目录')
    return `<section class="box col git-panel">
      <div class="between"><b>${staged?tr('父级临时分支'):escapeHTML(repo.branch)}</b>${tag(status,repo.recheck?'wait':'on')}</div>
      ${repo.stage&&old!==next?`<small class="run-id">${escapeHTML(repo.stage.reference)}</small>`:''}
      ${repo.incoming?`<small title="${escapeHTML(repo.incoming.reference)}">${tr('子图集成')}　${escapeHTML(repo.incoming.base.slice(0,10))} → ${escapeHTML(repo.incoming.tip.slice(0,10))}</small>`:''}
      <small>${escapeHTML(repo.repository)}</small>
      <code title="${escapeHTML(old+' → '+next)}">${repo.preview?tr('预览提交')+'　':''}${escapeHTML(old.slice(0,10))} → ${escapeHTML(next.slice(0,10))}</code>
      ${repo.snapshot&&repo.snapshot!==next?`<small title="${escapeHTML(repo.snapshot)}">${tr('方案快照')}　${escapeHTML(repo.snapshot.slice(0,10))}</small>`:''}
      ${repo.author?`<small>${tr('作者')}　${escapeHTML(repo.author)}</small>`:''}
      ${repo.committer&&repo.committer!==repo.author?`<small>${tr('提交者')}　${escapeHTML(repo.committer)}</small>`:''}
      ${repo.commitMessage&&!repo.preview?`<p class="commit-message">${escapeHTML(repo.commitMessage)}</p>`:''}
      ${applied?button('gitCommit',tr('查看提交'),'link',next):''}
      ${repo.root?`<small>${tr('工作区')}　${escapeHTML(repo.root)}</small>`:''}
      ${repo.patch?`<small>${tr('补丁')}　${escapeHTML(repo.patch)}</small>`:''}
      ${fileList(repo.files)}
      ${diff?`<details><summary>${tr('查看代码差异')}</summary><pre>${diff}</pre>
        ${repo.truncated?`<small>${tr('仅显示前 128 KB，可用 Git 核对完整提交。')}</small>`:''}</details>`:''}
    </section>`
  }).join('')
}

async function showGitCommit(commit){
  try{
    const entry=await services.gitCommit({workflow:active.id,commit})
    entry.recheck=false
    entry.commitMessage??=entry.message
    dialog(tr('本地 Git 提交'),`<small class="run-id">${escapeHTML(entry.new)}</small>${gitPanel([entry])}`,'',null,true)
    const diff=modal.querySelector('.git-panel details')
    if(diff)diff.open=true
  }catch(error){sessionNotice(error.message||tr('无法读取提交'))}
}

function agentFiles(node,plan,i){
  const runs=flowRuns(node).filter(r=>r.plan===plan.id&&r.platform===platformIds()[i])
  const run=runs.find(r=>r.status==='review')||
    runs.find(r=>r.run===node.acceptedRuns?.[platformIds()[i]])||
    runs.find(r=>r.status==='accepted')
  if(!run?.result?.files?.length)return ''
  return `<div class="box col">
    ${header(run.result.git?tr('Git 实际改动'):tr('交付文件'),tag(runLabel(run),'on'))}
    <div class="col" id="codeReport" data-run="${escapeHTML(run.run)}">${reportFiles(run.result.files,run.result.git)}</div>
    ${deliveryLinkButton(run)}${button('runDetails',tr('查看验收证据'),'link',run.run)}</div>`
}
function checkResults(checks,runId){
  if(!Array.isArray(checks))return ''
  return checks.map(check=>{
    if(!check?.name)return `<p>${escapeHTML(JSON.stringify(check))}</p>`
    const status={passed:tr('通过'),failed:tr('失败'),skipped:tr('已跳过')}[check.status]
    const details=[check.device,check.command,check.exitCode==null?'':tr('退出码 ')+check.exitCode,check.duration==null?'':check.duration+tr(' 秒')].filter(Boolean)
    const files=Array.isArray(check.files)?check.files:[]
    return `<section class="check-result">
      <div class="between"><b>${escapeHTML(checkName(check.name))}</b>${tag(status||tr('未核验'),check.status==='passed'?'good':'wait')}</div>
      <p>${escapeHTML(check.summary)}</p>
      ${details.length?`<small>${escapeHTML(details.join(' · '))}</small>`:''}
      ${files.filter(file=>file?.id&&runId).map(file=>`<div class="evidence-file">
        ${button('viewEvidence',icon(file.mime?.startsWith('image/')?'Eye':'FileText',14)+escapeHTML(file.name)+' · '+Math.ceil(file.size/1024)+' KB','link',runId+':'+file.id)}
        <div hidden class="evidence-preview"></div></div>`).join('')}
    </section>`
  }).join('')
}
async function viewEvidence(trigger){
  const id=trigger.dataset.id
  const panel=trigger.nextElementSibling
  if(panel.childElementCount){panel.hidden=!panel.hidden;return}
  trigger.disabled=true
  try{
    const [run,artifact]=id.split(':')
    const result=await services.runArtifact({run,id:artifact})
    const content=document.createElement(result.image?'img':'pre')
    if(result.image){content.src=result.image;content.alt=trigger.textContent}
    else content.textContent=result.text
    panel.replaceChildren(content)
    panel.hidden=false
  }catch(error){sessionNotice(error.message||tr('读取附件失败'))}
  finally{trigger.disabled=false}
}
function reportEvidence(evidence){
  if(evidence==null)return ''
  const items=Array.isArray(evidence)?evidence:[evidence]
  return items.map(item=>{
    if(typeof item==='string')return `<p>${escapeHTML(item)}</p>`
    if(!item||typeof item!=='object'||Array.isArray(item))return `<pre>${escapeHTML(JSON.stringify(item))}</pre>`
    const {summary,text,command,exitCode,log,...extra}=item
    const lines=[['',summary],['',text],[tr('命令'),command],[tr('退出码'),exitCode],[tr('日志'),log]]
      .filter(([,value])=>value!=null)
      .map(([label,value])=>{
        const content=escapeHTML(typeof value==='object'?JSON.stringify(value):value)
        return label?`<small>${label}　${content}</small>`:`<p>${content}</p>`
      }).join('')
    const other=Object.keys(extra).length||!lines?`<pre>${escapeHTML(JSON.stringify(extra,null,2))}</pre>`:''
    return `<section class="check-result">${lines}${other}</section>`
  }).join('')
}
function reportBody(report,runId){
  if(!report)return ''
  const {reportVersion,summary,files,next,evidence,status,previous,note,reason,git,commitMessage,reportedFiles,checks,verification,integrationCheck,developerRequest,developer,...extra}=report
  const message=summary||note||reason||(previous?tr('上一步　')+previous:'')
  const version=value=>value==null?'':`<small>${tr('交付协议 v')}${escapeHTML(value)}</small>`
  return `${version(reportVersion)}${message?`<p>${escapeHTML(message)}</p>`:''}${reportFiles(files,git)}${gitPanel(git)}
    ${commitMessage&&git?.[0]?.commit?`<p class="commit-message">${tr('建议提交说明')}　${escapeHTML(commitMessage)}</p>`:''}
    ${reportedFiles?.length?`<details><summary>${tr('Agent 填写的文件清单')}</summary>${fileList(reportedFiles)}</details>`:''}
    ${reportEvidence(evidence)}
    ${checkResults(checks,runId)}
    ${integrationCheck?.repositories?.map(repo=>`<small title="${escapeHTML(repo.repository)}">${tr('第 {0} 轮集成复验',escapeHTML(integrationCheck.round))} · ${escapeHTML(reportName(repo.repository))}　${escapeHTML(repo.old.slice(0,10))} → ${escapeHTML(repo.new.slice(0,10))}</small>`).join('')||''}
    ${verification?`<div class="col"><h3>${integrationCheck?tr('集成复验'):tr('独立验收')} · ${escapeHTML(verification.reviewer)}</h3>
      ${version(verification.reportVersion)}<p>${escapeHTML(verification.summary)}</p>
      ${reportEvidence(verification.evidence)}${checkResults(verification.checks,runId)}</div>`:''}
    ${next?`<p>${tr('下一步')}　${escapeHTML(next)}</p>`:''}
    ${Object.keys(extra).length?`<pre>${escapeHTML(JSON.stringify(extra,null,2))}</pre>`:''}`
}
function assistanceReceipt(detail){
  const result=detail.result
  if(!result?.report)return assistanceEvidence(detail)
  const {executor,decision,scope,permission}=result
  const identity=target=>target?[providerNames[target.provider],target.threadId].filter(Boolean).join(' · '):''
  const lines=[
    decision&&tr('审批人　')+(decision.source==='user'?tr('用户'):identity(decision.reviewer)),
    executor&&tr('执行者　')+identity(executor),
    scope&&tr('授权范围　')+assistanceScopes[scope],
    permission&&tr('获批命令　')+JSON.stringify(permission.command),
    permission?.workingDirectory,
    result.report.next
  ]
  return {...assistanceEvidence(result.report),next:lines.filter(Boolean).join('\n')}
}
function assistanceEvidence({summary,evidence,files,next}){
  return {summary,evidence,files,next}
}
function recoveryReceipt(detail){
  const {completedScenarios,pendingScenarios}=detail.report
  const lines=[
    completedScenarios?.length&&tr('已测场景')+'　'+completedScenarios.join(tr('、')),
    pendingScenarios?.length&&tr('待补测场景')+'　'+pendingScenarios.join(tr('、')),
    detail.source!=='diagnosis'&&detail.strategy
  ]
  return {...assistanceEvidence(detail.report),next:lines.filter(Boolean).join('\n')||detail.report.next}
}
function runCard(run,view){
  const reviewing=run.status==='review'
  const agent=runAgent(run)
  const assignment=activeDelegation(run)
  const source=run.source==='draft'?tr('草稿 r'):tr('发布 v')
  const actions=liveAssistance(run)?[]:taskActions(run)
  if(run.status==='failed'&&!run.workflowPaused&&latestRuns.get(runSlot(run))===run){
    actions.push(button('retryFailed',tr('重试任务'),'link',run.run))
  }else if(reviewing){
    actions.push(button('acceptRun',tr('人工验收'),'link',run.run),button('rejectRun',tr('退回'),'link danger',run.run))
  }else if(openRun(run)){
    if(!run.workflowPaused&&run.status!=='blocked'){
      const available=run.status==='queued'||expiredRun(run)
      const needsNative=available&&run.execution?.mode==='native'
      if(available||run.pendingListener){
        if(assignment)actions.push(button('copyDelegation',icon('Copy',13)+tr('复制转派指令'),'link',run.run))
        else if(!needsNative||run.sourcePolicy!=='native-only')actions.push(button('delegateRun',tr('执行 / 转派'),'link',run.run))
      }
      const canTake=(available||run.pendingListener)&&assignment?.mode!=='cli'&&!(assignment?.reporter&&inactiveParent(assignment))
      const copyLabel=needsNative?tr('复制委派指令'):canTake?tr('复制接手指令'):tr('复制查看指令')
      if(run.execution?.mode!=='session')actions.push(button('copyRun',icon('Copy',13)+copyLabel,'link',run.run))
    }
    actions.push(button('cancelRun',tr('取消任务'),'link danger',run.run))
  }
  return `<section class="box col run-card">
    <div class="between">${ell(runPlatform(run)+' · '+run.nodeName)}${tag(runLabel(run),reviewing?'wait':openRun(run)?'on':run.status==='accepted'?'good':run.status==='failed'?'danger':'')}</div>
    <small>${escapeHTML(run.planTitle)} · ${escapeHTML(agent)} · ${source}${run.revision}</small>
    ${run.agent==='本机开发者'&&run.status==='claimed'&&!expiredRun(run)?`<small class="task-lease">${tr('已领取至')} ${leaseTime(run)}</small>`:''}
    ${assignment?`<small>${escapeHTML(delegationSummary(assignment))}</small>`:''}
    ${run.instanceId&&view!=='instance'?`<small title="${escapeHTML(run.instanceId)}">${tr('Swarm 实例 ·')} ${escapeHTML(view==='details'?run.instanceId:run.instanceId.slice(0,8))}</small>`:''}
    ${run.sourcePolicy&&run.phase!=='verify'?`<small>${tr('开发来源 ·')} ${sourcePolicies[run.sourcePolicy]}</small>`:''}
    ${run.execution&&!(run.instanceId&&run.execution.mode==='pending')?`<small>${escapeHTML(executionLabel(run.execution))}</small>`:''}
    ${run.execution?.sandbox?`<small>${tr('Codex 沙箱 ·')} ${escapeHTML(run.execution.sandbox)} · ${run.execution.taskNetworkAccess?tr('允许联网'):tr('网络受限')}</small>`:''}
    ${assistancePanel(run)}
    ${run.status==='claimed'&&run.progress?.recovery?.pendingScenarios?.length?`<small>${tr('待补测场景')}　${escapeHTML(run.progress.recovery.pendingScenarios.join(tr('、')))}</small>`:''}
    ${failureDelivery(run)}
    ${run.execution?.sessionId&&run.execution.mode!=='cli'?`<small>${run.execution.request?.sessionPolicy==='fixed'?tr('指定会话'):tr('建议续接')} · ${escapeHTML(run.execution.sessionId)}</small>`:''}
    ${run.execution?.mode==='session'&&openRun(run)?deliveryActions(run.execution.requestId):''}
    ${run.status==='blocked'?`<p>${escapeHTML(run.blockReason)}</p>`:''}
    ${!run.assistance&&run.progress&&openRun(run)&&!reviewing?`<p>${run.progress.percent==null?'':escapeHTML(String(run.progress.percent))+'% · '}${escapeHTML(run.execution?.mode==='cli'&&run.execution.provider!=='custom'?statusText(run.progress.summary):run.progress.summary)}</p>`:''}
    ${run.status==='review'&&run.autoPaused?`<p class="danger">${tr('自动生效暂停 ·')} ${escapeHTML(run.autoPaused)}</p>`:''}
    ${run.repairs?`<small>${tr('已返工')} ${run.repairs} / ${run.acceptance.maxRepairs} ${tr('次')}</small>`:''}
    ${run.result?`<p>${escapeHTML(run.result.verification?.summary||run.result.summary)}</p>`:run.handoff?`<p>${tr('下一步')}　${escapeHTML(run.handoff.next)}</p>`:''}
    <div class="row">${actions.join('')}${view==='details'?'':button('runDetails',tr('详情'),'link',run.run)}</div>
  </section>`
}
function reviewDelivery(run){
  if(run.instanceId||run.execution?.mode!=='cli'||run.autoPending)return ''
  const main=data.flows.find(flow=>flow.id===run.workflow)?.mainAgent
  const provider=run.execution.noticeProvider||'codex'
  if(!run.execution.failureThread)return `<small>${tr('派发时未绑定桌面总会话')}</small>`
  if(main?.source!=='desktop'||main.provider!==provider||main.sessionId!==run.execution.failureThread){
    return `<small>${tr('总会话绑定已变更，无法向原会话补发')}</small>`
  }
  const enabled=notificationEnabled(projectConfig.agents?.[provider],'review')
  const status=enabled?tr('本次待验收尚未通知'):tr('待验收自动通知已关闭')
  return `<div class="row"><small>${escapeHTML(providerNames[provider])} · ${status}</small>
    ${button('notifyReview',tr('通知总 Agent'),'link',run.run)}</div>`
}
async function notifyReview(id){
  const project=data.groupId
  const run=runCache.get(id)
  if(run?.status!=='review'||run.autoPending)return sessionNotice(tr('任务状态已变化，请刷新记录'))
  try{
    const result=await services.notifyReview({project,run:id})
    if(project!==data.groupId)return
    await pollRuns()
    const message=statusText(result.delivery?.error||result.delivery?.warning)||deliveryLabel({status:result.status})
    sessionNotice(tr('待验收通知 · ')+message)
  }catch(error){
    sessionNotice(error.message||tr('无法发送待验收通知，请检查总会话绑定'))
  }
}
function failureDelivery(run){
  const notice=run.failureNotice||run.taskNotice
  if(!notice){
    if(run.status==='review')return reviewDelivery(run)
    if(run.status!=='failed'||run.instanceId||run.execution?.mode!=='cli')return ''
    return `<small>${tr('本次运行没有总会话通知记录')}</small>${button('copyFailure',tr('复制失败摘要'),'link',run.run)}`
  }
  const done=['cancelled','received'].includes(notice.status)
  const label=notice.event==='review'?tr('待验收通知'):tr('总会话')
  return `<div class="col"><small>${escapeHTML(providerNames[notice.provider]||"Codex")} ${label} · <span data-delivery="${escapeHTML(notice.requestId)}">${deliveryLabel(notice)}</span>${!done&&(notice.error||notice.warning)?' · '+escapeHTML(statusText(notice.error||notice.warning)):''}</small>
    ${done?'':`<div class="row">${button('openDelivery',tr('打开总会话'),'link',notice.requestId)}${button('copyDelivery',tr('复制通知指令'),'link',notice.requestId)}${redeliverButton(notice.requestId)}</div>`}</div>`
}
function copyFailure(id){
  const run=runCache.get(id)
  if(!run||run.status!=='failed')return sessionNotice(tr('请刷新执行记录'))
  const flow=data.flows.find(flow=>flow.id===run.workflow)
  const next=run.result?.verification?.next||run.result?.next
  const lines=[flow?.name,run.nodeName+' · '+runPlatform(run)+' · '+runLabel(run),
    failureReason(run),next&&tr('下一步　')+next,tr('DevFlow 运行 ID　')+run.run]
  return copyAgentText(tr('失败摘要'),lines.filter(Boolean).join('\n'))
}
function instanceHistory(runs){
  const groups=new Map()
  for(const run of runs){
    const key=run.instanceId||run.run
    if(!groups.has(key))groups.set(key,[])
    groups.get(key).push(run)
  }
  return [...groups.values()].map((tasks,index)=>{
    const first=tasks[0]
    if(!first.instanceId)return runCard(first)
    const counts=new Map()
    for(const task of tasks){
      const label=runStateLabel(task)
      counts.set(label,(counts.get(label)||0)+1)
    }
    const summary=[...counts].map(([label,count])=>label+' '+count).join(' · ')
    const expanded=index===0||tasks.some(openRun)
    return `<details class="run-instance" ${expanded?'open':''}>
      <summary title="${escapeHTML(first.instanceId)}">${tr('Swarm 实例 ·')} ${escapeHTML(first.instanceId.slice(0,8))}
        <span class="muted small">${escapeHTML(summary)}</span>
      </summary>
      <div class="col">${tasks.map(task=>runCard(task,'instance')).join('')}</div>
    </details>`
  }).join('')
}
function runHistory(node){
  const runs=flowRuns(node)
  const history=node?node.history:active.history
  if(!runs.length)return eventList(history)
  const cards=node?runs.map(runCard).join(''):instanceHistory(runs)
  return `<div class="col run-list">${cards}</div>${history.length?eventList(history):''}`
}
function showReviews(node,work){
  const runs=flowRuns(node).filter(r=>r.status==='review'&&work.includes(platformIds().indexOf(r.platform)))
  if(runs.length===1)return decideRun(runs[0],true)
  if(runs.length)return dialog(tr('选择待验收任务'),runs.map(runCard).join(''))
  toast(tr('请刷新执行记录'))
}
function sessionCard(run,event){
  const session=event.detail
  const name=providerNames[session.provider]||tr('其他 Agent')
  const resume=['codex','claude'].includes(session.provider)||session.provider==='antigravity'&&session.source==='cli'
  const time=new Date(event.createdAt*1000).toLocaleString(appLocale)
  return `<div class="box col run-card">
    <div class="between"><b>${name} · ${session.source==='desktop'?tr('桌面端'):'CLI'}</b>
      <small>${tr('第 {0} 次领取',event.generation)} · ${time}</small></div>
    ${session.summary?`<p>${escapeHTML(session.summary)}</p>`:''}
    <small>${tr('会话')}　${escapeHTML(session.sessionId)}<br>${tr('目录')}　${escapeHTML(session.cwd)}
      ${session.logPath?`<br>${tr('日志')}　${escapeHTML(session.logPath)}`:''}</small>
    <div class="row">
      ${resume?button('resumeSession',tr('打开 ')+name+tr(' 原会话'),'link',run.run+':'+event.sequence):''}
      ${session.resumeCommand?button('copyResume',icon('Copy',13)+tr('复制 CLI 续接命令'),'link',session.resumeCommand):''}
      ${button('copySessionId',icon('Copy',13)+tr('复制会话 ID'),'link',session.sessionId)}
    </div></div>`
}
function environmentSummary(detail){
  const lines=[statusText(detail.summary)]
  for(const entry of detail.environment){
    lines.push(entry.directory+' · '+entry.freeMb+tr(' MiB 可用'))
    if(entry.missingDependencies?.length)lines.push(tr('待恢复依赖 · ')+entry.missingDependencies.join(tr('、')))
    if(entry.cacheDir)lines.push(tr('依赖缓存 · ')+entry.cacheDir)
    if(entry.cacheWarning)lines.push(statusText(entry.cacheWarning))
  }
  return lines.join('\n')
}
function workspaceSummary(workspace,mode){
  const lines=workspace.bindings.filter(b=>b.role!=='仅参考').map(b=>b.directory)
  if(mode==='shared')lines.unshift(tr('同仓串行共享'))
  for(const repo of workspace.repositories||[]){
    lines.push(tr('基线 ')+repo.base.slice(0,10)+' → '+(repo.staged?tr('父级临时分支'):repo.branch))
    if(repo.reusedFrom)lines.push(tr('沿用已有工作树'))
    else if(repo.clonedBytes)lines.push(tr('写入时复制 · {0}',worktreeSize(repo.clonedBytes)))
    if(repo.incoming)lines.push(tr('子图集成 ')+repo.incoming.tip.slice(0,10))
    if(repo.conflicts?.length)lines.push(tr('领取时的冲突文件　')+repo.conflicts.join(tr('、')))
  }
  return lines.join('\n')
}
const cleanupReasons=localizedLabels({
  superseded:'已验收的旧副本',staged_cache:'子任务已验收，清理构建缓存',
  retry:'全新重试',expired:'保留期已满',downstream:'直接下游已全部验收',workflow:'工作流已全部验收',
  parent:'父任务已集成验收',manual:'手动清理'
})
function cleanupSummary(detail){
  const reason=cleanupReasons[detail.reason]
  const protection=detail.protection==='changed'?tr('工作区状态已变化'):worktreeReasons[detail.protection]
  const reclaimed=detail.bytes?tr('已清理 {0}',worktreeSize(detail.bytes)):''
  return [reason,protection,reclaimed,detail.root].filter(Boolean).join(' · ')
}
async function restoreWorktree(run){
  toast(tr('正在核对并重建验收工作区…'))
  const result=await services.restoreWorktree(run)
  if(result.opened&&result.roots.length===1)toast(tr('已打开验收工作区'))
  else dialog(tr('验收工作区'),`<pre>${escapeHTML(result.roots.join('\n'))}</pre>`)
}
async function runDetails(run,previous=null){
  try{
    const [events,context]=await Promise.all([services.runEvents({run:run.run}),services.runContext({run:run.run})])
    const sessions=events.filter(e=>e.kind==='session').reverse()
    const logs=events.filter(e=>e.kind==='agent_log').map(e=>e.detail.summary)
    const consoleView=logs.length?`<section class="col"><h3>${tr('执行日志')}</h3><pre class="agent-log" tabindex="0" aria-label="${tr('执行日志')}">${escapeHTML(logs.join('\n'))}</pre></section>`:''
    const details=events.filter(e=>!['heartbeat','session','agent_log'].includes(e.kind)).map(e=>{
      const time=new Date(e.createdAt*1000).toLocaleString(appLocale)
      const reviewing=e.kind==='accepted'||e.kind==='rejected'
      const actor=reviewing?(e.detail.reviewer||tr('人工验收')):e.agent
      const detail=['failure_notice','task_notice'].includes(e.kind)?{summary:tr('总会话 · ')+deliveryLabel(e.detail)}:
        e.kind==='assistance_result'?assistanceReceipt(e.detail):
        ['recovery','recovery_requested'].includes(e.kind)?recoveryReceipt(e.detail):
        e.kind==='checkpoint'?{summary:e.detail.summary,next:e.detail.permission?.reason}:
        e.kind.startsWith('assistance')?{summary:e.detail.summary}:
        e.kind==='workspace'?{summary:workspaceSummary(e.detail,run.worktreeMode)}:
        e.kind==='workspace_restored'?{summary:e.detail.repositories.map(repo=>repo.root).join('\n')}:
        ['workspace_removed','workspace_retained'].includes(e.kind)?{summary:cleanupSummary(e.detail)}:
        e.kind==='environment'?{summary:environmentSummary({summary:tr('执行环境检查通过'),environment:e.detail})}:
        e.kind==='progress'&&Array.isArray(e.detail.environment)?{summary:environmentSummary(e.detail)}:
        e.kind==='delivered'?{summary:e.detail.listener}:
        e.kind==='delegated'?{summary:e.detail.agent+' · '+delegationSummary(e.detail)}:
        e.kind==='notified'?{summary:(e.detail.recipient==='main'?tr('总 Agent'):e.detail.recipient)+' · '+e.detail.summary}:
        e.kind==='queued'&&e.detail.phase==='verify'&&e.detail.integrationRound?{summary:tr('已安排第 {0} 轮集成复验',e.detail.integrationRound)}:
        e.kind==='queued'&&e.detail.phase?{summary:e.detail.phase==='verify'?tr('已安排独立验收'):tr('第 {0} 次返工',e.detail.repairs)}:
        e.kind==='dispatch'?{summary:executionLabel(e.detail,true)}:
        reviewing?{note:e.detail.note,git:e.detail.git}:e.detail
      return `<div class="log"><h3>${escapeHTML(runNames[e.kind]||e.kind)} ${escapeHTML(actor)}</h3>
        ${reportBody(detail,run.run)}<small>${time}${e.generation?' · '+tr('第 {0} 次领取',e.generation):''}</small></div>`
    }).join('')
    const restore=run.status==='accepted'&&(context.workspaceRemoved||events.some(e=>e.kind==='workspace_removed'))
      ?`<div class="row">${button('restoreWorktree',tr('打开验收工作区'),'btn',run.run)}
        <small class="muted">${tr('按需从方案快照重建，自动清理开启时保留 24 小时。')}</small></div>`:''
    const body=runCard(run,'details')+restore+taskDefinitionPanel(context.taskDefinition,context.description)+consoleView+`
      <section class="col">
        <div class="between"><h3>${tr('Agent 会话')}</h3>${button('copyContext',icon('Copy',13)+tr('复制上下文'),'link',run.run)}</div>
        ${sessions.map(e=>sessionCard(run,e)).join('')}
        <div class="two">
          ${button('openCodex',tr('新建 Codex 对话'),'btn',run.run)}
          ${button('openAntigravity',tr('新建 Antigravity 对话'),'btn',run.run)}
          ${button('openClaude',tr('复制指令并打开 Claude'),'btn',run.run)}
        </div>
        <small id="session-status" role="status" class="muted">${tr('Codex 和 Antigravity 新对话预填任务指令。Claude Code 需粘贴指令，续接原会话需本机支持。')}</small>
      </section>
      <small class="run-id">${escapeHTML(run.run)}</small><div>${details}</div>`
    if(previous){
      if(!previous.isConnected||!modal.open||Number(previous.dataset.sequence)>run.sequence)return
      previous.dataset.sequence=run.sequence
      previous.dataset.label=runLabel(run)
      const prior=previous.querySelector('.agent-log')
      const follow=!prior||prior.scrollHeight-prior.scrollTop-prior.clientHeight<20
      const top=prior?.scrollTop||0
      previous.innerHTML=body
      const log=previous.querySelector('.agent-log')
      if(log)log.scrollTop=follow?log.scrollHeight:top
      return
    }
    dialog(tr('执行详情 · ')+run.nodeName,`<div id="run-detail" class="stack" data-run="${escapeHTML(run.run)}" data-sequence="${run.sequence}" data-label="${escapeHTML(runLabel(run))}">${body}</div>`)
    const log=modal.querySelector('.agent-log')
    if(log)log.scrollTop=log.scrollHeight
  }catch(e){toast(e.message||tr('读取记录失败'))}
}
function sessionNotice(text){
  const status=modal.open&&$('session-status')
  if(status)status.textContent=text
  else toast(text)
}
async function copyAgentText(title,text){
  try{await navigator.clipboard.writeText(text);sessionNotice(tr('已复制 ')+title)}
  catch{dialog(title,`<textarea readonly>${escapeHTML(text)}</textarea>`);modal.querySelector('textarea').select()}
}
async function copyDelegation(run){
  try{
    const context=await services.runContext({run})
    if(!activeDelegation(context))return sessionNotice(tr('委派已变化，请刷新任务'))
    const text=`${tr('用 $devflow 核对 run context --run')} ${run} ${tr('和最新交接记录，按我指定的执行者和方式转派。使用 agent delegate --run')} ${run} --replace ${context.delegation.id}${tr('，核对新委派及收件箱。')}`
    await copyAgentText(tr('转派指令'),text)
  }catch(e){sessionNotice(e.message||tr('读取委派失败'))}
}
async function copyRun(run,includeContext=false){
  try{
    const {prompt,...context}=await services.runContext({run})
    if(includeContext)await copyAgentText(tr('任务上下文'),prompt+'\n\n'+JSON.stringify(context,null,2))
    else await copyAgentText(tr('任务指令'),prompt)
  }catch(e){sessionNotice(e.message||tr('读取上下文失败'))}
}
async function openRunSession(id,target){
  const [run,sequence]=id.split(':')
  try{await services.openRunSession({run,target,sequence:sequence?Number(sequence):null})}
  catch(e){sessionNotice(e.message||tr('打开会话失败，请复制上下文'))}
}

function cancelRun(run){
  const requestId=uid()
  dialog(tr('取消任务'),`<p>${runPlatform(run)} · ${escapeHTML(run.nodeName)}${tr('。取消后当前领取失效，执行记录将保留。')}</p>`,
    tr('确认取消'),()=>locked(async()=>{
      const result=await services.cancelRun({requestId,run:run.run})
      await syncRuns()
      finish(result.stopping?tr('已取消任务，正在等待 Agent 停止'):tr('已取消任务'))
    }))
}
function decideRun(run,accept){
  if(!getNode(run.node))return toast(tr('节点已变更，请刷新执行记录'))
  const requestId=uid()
  locked(async()=>{
    const decision={run:run.run,accept,note:'',revision:storage.revision}
    const context=await services.runContext({run:run.run})
    const preview=accept&&run.result?.git?await services.reviewRun({requestId,decision,preview:true}):null
    reviewDialog(run,context.taskDefinition,requestId,decision,preview?.git)
  })
}

function reviewDialog(run,node,requestId,decision,updates){
  const {accept}=decision
  const title=accept?tr('人工验收'):tr('退回结果')
  const checks=node.checks.filter(c=>run.acceptance?.rules?.[c]?.required!==false).map(c=>`<label class="check"><input type="checkbox" required>${escapeHTML(checkName(c))} · ${tr('已通过')}</label>`).join('')
  const recheck=updates?.some(repo=>repo.recheck)
  const confirm=recheck?tr('已在新基线上复验并核对试集成结果'):updates?tr('已核对集成目标和实际改动'):tr('已在工程中核实改动和应用结果')
  const report=updates?{...run.result,files:[],git:updates.map(repo=>({...repo,preview:!!repo.commitMessage}))}:run.result
  const delivery=updates?.find(repo=>repo.commitMessage)
  const editor=delivery?field(tr('Git 提交说明'),`<textarea name="commitMessage" required maxlength="4096">${escapeHTML(delivery.commitMessage)}</textarea>`):''
  const applies=updates?.some(repo=>repo.old!==repo.new)
  const staged=updates?.some(repo=>repo.stage)
  const destination=staged?tr('父级临时分支'):tr('本地目标分支')
  dialog(title,`${taskDefinitionPanel(node)}<section class="box col run-card"><h3>${runPlatform(run)} · ${escapeHTML(node.name)} · ${escapeHTML(run.planTitle)}</h3>
      ${reportBody(report,run.run)}</section>
    ${editor}
    ${accept?checks+`<label class="check"><input type="checkbox" required>${confirm}</label>`:''}
    ${applies?`<p class="note">${tr('通过后将改动合入')}${destination}${tr('，并切换该平台的生效方案。')}</p>`:''}
    ${field(tr('验收记录'),`<textarea name="note" maxlength="1000" ${accept?'':'required'} placeholder="${accept?tr('可填写验证依据'):tr('填写退回原因')}"></textarea>`)}`,
    applies?(staged?tr('通过并合入父级'):tr('通过并应用到本地')):accept?tr('确认通过'):tr('确认退回'),form=>locked(async()=>{
      decision.note=form.get('note').trim()
      const verifiedHeads=updates?.map(repo=>repo.old)||[]
      const commitMessage=form.get('commitMessage')?.trim()
      const result=await services.reviewRun({requestId,decision,preview:false,verifiedHeads,commitMessage})
      if(!await refreshProject(result))return
      undoStack=[];redoStack=[]
      if(result.next){
        selected=result.next.node;focused=-1;tab=2;multi.clear()
      }
      finish(result.next?tr('已通过，')+executionMessage([result.next,...(result.additionalNext||[])]):accept?tr('已记录验收通过'):tr('已退回结果'))
      if(result.next)revealNode(selected)
    }),!!updates)
}

function rollbackGit(node,index,platformIndex){
  const requestId=uid()
  const plan=node.plans[index]
  locked(async()=>{
    const rollback={workflow:active.id,node:node.id,platform:platformIds()[platformIndex],
      plan:plan.id,revision:storage.revision,note:''}
    const preview=await services.rollbackPlan({requestId,rollback,preview:true})
    const affected=preview.verifyNodes.map(id=>getNode(id)?.name).filter(Boolean)
    const title=platformName(platformIndex)+tr(' · 回退到方案 ')+planLetter(node,index)
    dialog(title,`<h3>${escapeHTML(node.name)} · ${escapeHTML(plan.title)}</h3>
      ${gitPanel(preview.git)}
      ${affected.length?`<p>${tr('下游复验')}　${escapeHTML(affected.join(tr('、')))}</p>`:''}
      ${preview.staleRuns.length?`<p class="danger">${tr('将使')} ${preview.staleRuns.length} ${tr('项运行失效')}</p>`:''}
      ${field(tr('决策记录'),`<textarea name="note" maxlength="1000" placeholder="${tr('可选，记录回退原因')}"></textarea>`)}
      <label class="check"><input type="checkbox" required>${tr('已核对回退范围及验收项，确认应用到')}${preview.git.some(repo=>repo.stage)?tr('父级临时分支'):tr('本地目标分支')}</label>`,
      tr('确认回退'),form=>locked(async()=>{
        rollback.note=form.get('note').trim()
        rollback.expectedHeads=preview.git.map(repo=>repo.old)
        const result=await services.rollbackPlan({requestId,rollback,preview:false})
        if(!await refreshProject(result))return
        undoStack=[];redoStack=[]
        focused=-1
        tab=0
        finish(tr('已回退到方案 ')+planLetter(node,index))
        revealNode(node.id)
      }),true)
  })
}

function assistanceLabel(ticket){
  const {status,decision,policy}=ticket
  if(status==='paused')return tr('等待恢复后台')
  if(status==='assisting')return tr('前台执行中')
  if(ticket.requiresVerifier)return tr('请选择独立验收会话')
  if(status==='user')return tr('等待你的审批')
  if(ticket.decision?.action==='approve'&&ticket.policy.verificationSession&&ticket.threadId===ticket.policy.verificationSession.sessionId)return tr('等待独立验收会话执行')
  if(status==='approved'||decision?.action==='approve')return tr('等待总 Agent 执行')
  return policy.reviewer==='main'?tr('等待总 Agent 审批'):tr('等待审批')
}

const assistanceActions=localizedLabels({approve:'批准前台协助',background:'原权限重试',network:'允许单次联网',reject:'拒绝',resume:'恢复后台'})
function liveAssistance(run){
  return run.assistance&&run.status==='claimed'&&!expiredRun(run)&&run.assistance.deadline*1000>Date.now()
}
function waitingForUser(run){
  return liveAssistance(run)&&['user','paused'].includes(run.assistance.status)
}
function assistanceChoices(ticket){
  const {status,policy,decision,permission:{capabilities}}=ticket
  const approved=decision?.action==='approve'
  const ready=['user','created','sending','queued','waiting','received','failed','reconcile'].includes(status)
  const choices=[]
  if(status==='paused')choices.push('resume')
  if(ready&&!approved){
    if(ticket.canRetryCache)choices.push('background')
    if(ticket.canNetwork||ticket.canConfirmNetwork)choices.push('network')
    if(policy.scope!=='background'&&!(ticket.networkDenied&&capabilities?.includes('network')))choices.push('approve')
    if(!ticket.canRetryCache)choices.push('background')
  }
  if(ready||status==='approved')choices.push('reject')
  return choices
}
function assistancePanel(run,controls=true){
  const ticket=run.assistance
  if(!liveAssistance(run))return ''
  const {requestId,status,permission,policy,decision,deadline}=ticket
  const {command,workingDirectory,checkpoint,operation,reason,capabilities,expectedArtifacts,networkScope}=permission
  const ready=['user','created','sending','queued','waiting','received','failed','reconcile'].includes(status)
  const choices=run.workflowPaused?[]:assistanceChoices(ticket)
  const detail=(label,value)=>value?`<div><small>${escapeHTML(label)}</small><p>${escapeHTML(value)}</p></div>`:''
  return `<section class="assistance col">
    <div class="between"><strong>${escapeHTML(assistanceLabel(ticket))}</strong>${tag(assistanceScopes[policy.scope],'wait')}</div>
    <small>${escapeHTML(providerNames[ticket.provider]||ticket.provider)} · ${escapeHTML(ticket.threadId)} · ${new Date(deadline*1000).toLocaleTimeString(appLocale)} ${tr('到期')}</small>
    ${ticket.previousRequestId?detail(tr('第 {0} 次追加申请',ticket.followupDepth),tr('上一申请 {0} 已停止',ticket.previousRequestId)):''}
    ${detail(operation,reason)}
    <code>${escapeHTML(JSON.stringify(command))}</code>
    ${detail(tr('执行目录'),workingDirectory)}
    ${detail(tr('申请能力'),capabilities?.join(tr('、')))}
    ${capabilities?.includes('network')?detail(tr('联网用途'),networkPurposes[networkScope]||tr('未指定用途，需核实范围')):''}
    ${ticket.canNetwork||ticket.canConfirmNetwork?detail(tr('单次后台联网'),tr('覆盖下一个后台进程的所有操作')):''}
    ${ticket.canRetryCache?detail(tr('原权限重试'),tr('为下一次后台构建分配临时可写缓存，进程结束后回收。')):''}
    ${detail(tr('检查点'),checkpoint)}
    ${detail(tr('预期产物'),expectedArtifacts?.join(tr('、')))}
    ${detail(tr('审批意见'),decision?.note)}
    ${decision?.grantId?detail(tr('已复用工作流授权'),decision.grantId):''}
    ${detail(tr('前台心跳'),ticket.lastHeartbeat&&new Date(ticket.lastHeartbeat*1000).toLocaleTimeString(appLocale))}
    ${ticket.networkDenied?`<small>${tr('本节点禁止联网')}</small>`:''}
    ${ticket.result?.report?reportBody(assistanceEvidence(ticket.result.report),run.run):''}
    ${controls&&status!=='user'&&status!=='paused'?deliveryActions(requestId):''}
    ${ready&&status!=='received'?detail(tr('投递提示'),statusText(ticket.error||ticket.warning)):''}
    ${controls&&choices.length?`<div class="row">${choices.map(key=>button('assistDecision',assistanceActions[key],
      key==='reject'?'link danger':'btn',JSON.stringify([key,requestId]))).join('')}</div>`:''}
  </section>`
}
const pendingAssistance=()=>[...runCache.values()].filter(run=>
  liveAssistance(run)&&latestRuns.get(runSlot(run))===run)
function batchEligible(run){
  const ticket=run.assistance
  return waitingForUser(run)&&!run.workflowPaused&&run.phase!=='verify'&&!ticket.requiresVerifier&&
    !ticket.canTakeover&&ticket.permission.networkScope!=='upload'
}
function assistanceTitle(run){
  const flow=data.flows.find(item=>item.id===run.workflow)
  return [flow?.name,run.nodeName,runPlatform(run)].filter(Boolean).join(' · ')
}
function assistanceItems(runs){
  return runs.map(run=>{
    const title=ell(assistanceTitle(run))
    const select=batchEligible(run)
      ?`<label class="check"><input type="checkbox" name="approval" value="${escapeHTML(run.assistance.requestId)}">${title}</label>`
      :title
    return `<section class="col"><div class="between">${select}
      ${button('failureDetails',tr('执行详情'),'link',run.run)}</div>${assistancePanel(run)}</section>`
  }).join('')||`<p>${tr('当前没有待处理的协助请求')}</p>`
}
function updateBatchActions(panel,runs){
  const boxes=[...panel.querySelectorAll('[name=approval]')]
  const selected=new Set(boxes.filter(box=>box.checked).map(box=>box.value))
  const chosen=runs.filter(run=>selected.has(run.assistance.requestId)&&batchEligible(run))
  const first=chosen[0]
  const compatible=run=>!first||run.workflow===first.workflow&&run.assistance.status===first.assistance.status
  const available=new Set(runs.filter(compatible).map(run=>run.assistance.requestId))
  for(const box of boxes)box.disabled=!available.has(box.value)
  const bar=$('assist-batch')
  bar.hidden=!first
  if(!first)return
  const choices=assistanceChoices(first.assistance).filter(key=>
    chosen.every(run=>assistanceChoices(run.assistance).includes(key)))
  const ids=chosen.map(run=>run.assistance.requestId)
  bar.innerHTML=ell(tr('已选 {0} 项',ids.length))+(ids.length===1
    ? `<small>${tr('可继续勾选同一工作流的同类申请')}</small>`
    : choices.map(key=>button('assistDecision',assistanceActions[key],key==='reject'?'link danger':'btn',
        JSON.stringify([key,ids]))).join(''))
}
function refreshAssistanceDialog(){
  const review=$('assist-review')
  if(review&&!modal.querySelector('[type=submit]').disabled&&!review.isCurrent()){
    finish(tr('申请已结束或状态已变化'))
    return
  }
  const panel=$('assistance-items')
  if(!panel)return
  const runs=pendingAssistance().filter(run=>!panel.workflow||run.workflow===panel.workflow&&waitingForUser(run))
  runs.sort((a,b)=>Number(waitingForUser(b))-Number(waitingForUser(a)))
  const markup=assistanceItems(runs)
  if(panel.markup===markup)return
  const checked=new Set([...panel.querySelectorAll('[name=approval]:checked')].map(box=>box.value))
  panel.innerHTML=markup
  panel.markup=markup
  for(const box of panel.querySelectorAll('[name=approval]'))box.checked=checked.has(box.value)
  panel.onchange=()=>updateBatchActions(panel,runs)
  updateBatchActions(panel,runs)
}
function showAssistance(workflow){
  const flow=data.flows.find(item=>item.id===workflow)
  dialog(flow?flow.name+' · '+tr('处理权限申请'):tr('项目组权限协助'),
    '<div class="row assist-batch" id="assist-batch" hidden></div><div id="assistance-items" class="stack"></div>','',null,true)
  $('assistance-items').workflow=workflow
  refreshAssistanceDialog()
}
function confirmAssistance(action,requestId){
  const ids=Array.isArray(requestId)?requestId:[requestId]
  const group=data.groupId
  const pending=pendingAssistance()
  const runs=ids.map(id=>pending.find(item=>item.assistance.requestId===id))
  const run=runs[0]
  const batch=runs.length>1
  const isCurrent=()=>group===data.groupId&&runs.every((original,index)=>{
    const current=original&&runCache.get(original.run)
    return current&&latestRuns.get(runSlot(current))===current&&liveAssistance(current)&&!current.workflowPaused&&
      current.assistance.requestId===ids[index]&&current.assistance.status===original.assistance.status&&
      assistanceChoices(current.assistance).includes(action)&&(!batch||batchEligible(current)&&current.workflow===run.workflow)
  })
  if(!run||!isCurrent())return sessionNotice(tr('申请已结束，请刷新运行记录'))
  const label=assistanceActions[action]
  const remember=!batch&&action==='approve'&&run.assistance.canRemember
  const help={
    network:tr('仅下一次后台进程可以联网，适用于本次隔离工作区的全部操作。'),
    approve:run.assistance.canTakeover?tr('允许总 Agent 代执行或接管整个开发任务。'):tr('总 Agent 领取后在指定工作区执行，宿主可能另外要求批准。'),
    background:tr('在当前权限范围内重试受阻操作。'),reject:tr('本次执行将停止，保留工作区和检查点。'),resume:tr('将前台证据交回后台执行器继续开发。')
  }
  if(action==='background'&&runs.every(item=>item.assistance.canRetryCache))help.background=tr('为下一次后台构建分配临时可写缓存，进程结束后回收。')
  if(run.assistance.requiresVerifier)help.approve=tr('请选择未参与开发的独立桌面会话。批准后由该会话领取并提交验收证据。')
  else if(run.phase==='verify'&&run.assistance.policy.verificationSession)help.approve=tr('批准后由指定的独立验收会话领取并提交证据。')
  const title=batch?tr('已选 {0} 项',runs.length):run.nodeName
  const details=runs.map(item=>(batch?ell(assistanceTitle(item)):'')+assistancePanel(item,false)).join('')
  dialog(label+' · '+title,`<div id="assist-review" class="stack">${details}</div><p>${help[action]}</p>
    ${action==='approve'&&run.assistance.requiresVerifier?verifierFields():''}
    ${remember?`<label class="check"><input type="checkbox" name="rememberWorkflow">${tr('成功后在本工作流记住相同目录、命令和权限的前台操作，可在工作流设置中撤销。')}</label>`:''}
    ${action==='resume'?'':field(tr('审批意见'),`<textarea name="note" maxlength="1000" required>${label}</textarea>`)}`,
    label,async form=>{
      const submit=modal.querySelector('[type=submit]')
      if(submit.disabled)return
      submit.disabled=true
      try{
        const decision={action}
        if(remember&&form.has('rememberWorkflow'))decision.action='approve_workflow'
        if(action==='approve'&&run.assistance.requiresVerifier){
          decision.action='approve_verification'
          decision.session=readVerifier(form)
          if(!decision.session){submit.disabled=false;return}
        }
        if(action!=='resume')decision.note=form.get('note').trim()
        if(!isCurrent())return finish(tr('申请已结束或状态已变化'))
        let pendingDelivery=0
        if(batch){
          pendingDelivery=await services.decideAssistanceBatch({group,workflow:run.workflow,requestIds:ids,decision})
        }else await services.decideAssistance({group,requestId:ids[0],decision})
        if(data.groupId!==group)return
        if(submit.isConnected&&modal.open)finish(pendingDelivery
          ?tr('审批已提交，{0} 项等待重新投递',pendingDelivery):tr('已提交 · ')+label)
        await pollRuns()
      }catch(error){
        if(submit.isConnected&&modal.open){
          submit.disabled=false
          fail(error.message||String(error))
          await pollRuns()
        }
      }
    },batch)
  $('assist-review').isCurrent=isCurrent
}
