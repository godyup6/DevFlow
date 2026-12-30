'use strict'

const planLetter=(node,index)=>letter(node.plans[index].version??index)
const planTitle=plan=>plan.title.trim()||tr('未命名方案')
function planStatus(n,plan,live){
  if(plan.unconfigured)return tr('待配置')
  if(live)return tr('生效中')
  if(plan.draft||candidatePlatforms(n,plan).length)return tr('候选')
  return plan.abandoned?tr('已放弃'):tr('废案')
}

function sharedPlanIndex(node,platforms){
  const index=node.live[platforms[0]]
  return Number.isInteger(index)&&platforms.every(i=>node.live[i]===index)?index:-1
}
function livePlanPlatforms(n,index){
  const plan=n?.plans[index]
  if(!plan||n.unconfigured||plan.draft||plan.unconfigured||plan.abandoned)return []
  return scope(n).filter(i=>n.live[i]===index&&plan.targets.includes(i))
}
function planActions(n,index,menu=false,canRerun=true){
  if(!livePlanPlatforms(n,index).length)return ''
  const style=menu?'':'link'
  const size=menu?16:14
  const edit=button('editPlanInfo',icon('FilePenLine',size)+tr('编辑方案信息'),style,String(index))
  const run=canRerun?button('rerunPlan',icon('Play',size)+tr('重新执行方案'),style,String(index)):''
  return menu?edit+run:`<div class="between plan-actions">${edit}${run}</div>`
}
function editPlanInfo(n,index){
  if(!livePlanPlatforms(n,index).length)return toast(tr('请选择生效中的开发方案'))
  const plan=n.plans[index]
  const version=planLetter(n,index)
  const shared=plan.targets.filter(i=>nodeRole(n,i)!=='跳过'&&n.live[i]===index)
  dialog(tr('编辑方案信息'),`<div class="col plan-summary">
      <h3>${escapeHTML(n.name)} ${tr('· 方案')} ${version}</h3>
      <p class="note">${tr('本次修改适用于')} ${platformLabel(shared)}${tr('，保留方案版本和执行进度。')}</p>
    </div>
    ${field(tr('方案名称'),textInput('title',plan.title))}
    ${field(tr('实现方案'),`<textarea name="desc" rows="4" required maxlength="1500">${escapeHTML(plan.description)}</textarea>`)}
    ${field(tr('备注'),`<textarea name="note" maxlength="1000" placeholder="${tr('可选，补充约束或决策背景')}">${escapeHTML(plan.note)}</textarea>`)}`,
    tr('保存修改'),form=>{
      const title=form.get('title').trim()
      const description=form.get('desc').trim()
      const note=form.get('note').trim()
      if(title===plan.title&&description===plan.description&&note===(plan.note||''))return modal.close()
      const fields={title,description,note}
      modifyWorkflow({UpdatePlan:{node:n.id,plan:plan.id,fields}},()=>{
        multi.clear()
        selected=n.id;focused=index;tab=0
        finish(tr('方案 ')+version+tr(' 信息已保存'))
      })
    })
}

async function rerunPlan(n,index){
  const platforms=livePlanPlatforms(n,index)
  if(!platforms.length)return toast(tr('请选择生效中的开发方案'))
  if(waitForConfiguration(n))return
  const options=await executionOptions(n,platforms)
  if(!options)return
  const actions=options.actions.filter(item=>item.index===index&&!item.candidate)
  const work=actions.map(item=>item.i)
  const preferredAgents=[...new Set(actions.map(item=>item.preferredAgent))].join(' / ')
  if(!work.length)return toast(tr('请先处理正在执行的任务或完成上游任务'))
  const plan=n.plans[index]
  const version=planLetter(n,index)
  const choices=platforms.map(i=>{
    const ready=work.includes(i)
    return `<label class="check"><input type="checkbox" name="target" value="${i}" ${ready?'checked':'disabled'}>
      ${platformName(i)}${ready?'':currentRun(n,i)?tr('（已有任务）'):tr('（等待上游）')}</label>`
  }).join('')
  dialog(tr('重新执行方案'),`<div class="between">${tag(modes[active.mode]+tr('模式'),'on')}${tag(tr('冻结当前草稿'))}</div>
    <div class="box col">
      <h3>${escapeHTML(n.name)} ${tr('· 方案')} ${version} · ${escapeHTML(plan.title)}</h3>
      <span class="note">${escapeHTML(preferredAgents)} · ${escapeHTML(n.checks.map(checkName).join(tr('、')))}</span>
    </div>
    <div class="col"><h3>${tr('执行平台')}</h3><div class="row rerun-platforms">${choices}</div></div>
    ${executionFields()}
    ${field(tr('本次执行说明'),`<textarea name="instruction" maxlength="1000" placeholder="${tr('可选，描述需要修复的问题或复验的内容')}"></textarea>`)}
    <p class="note">${tr('仅在所选平台执行方案')} ${version}${tr('。本次运行将追加执行记录，验收后停止。')}</p>`,
    tr('创建任务'),form=>{
      const chosen=form.getAll('target').map(Number)
      const affected=work.filter(i=>chosen.includes(i))
      if(!affected.length)return fail(tr('请至少选择一个执行平台'))
      const execution=readExecution(form)
      if(execution)enqueueTasks(affected.map(i=>({node:n,index,i})),false,form.get('instruction').trim(),true,execution)
    })
}

function planGroup(n,plans,heading,expanded){
  const canAdd=scope(n).length>0
  const toggle=expanded?tr('收起'):tr('展开')
  plans.sort((a,b)=>Number(b.live)-Number(a.live)||Number(b.plan.draft)-Number(a.plan.draft)||b.index-a.index)
  return `<div class="row group-title">${heading}
      ${canAdd?actionIcon('canvasParallel','GitBranchPlus',tr('新建平行方案'),n.id):''}
      <button class="plan-toggle" data-do="togglePlans" data-id="${n.id}" aria-expanded="${expanded}"
        aria-label="${toggle}${tr('方案组')}" title="${toggle}${tr('方案组')}">${icon('ChevronDown',15)}${toggle}</button>
    </div>
    ${plans.map(entry=>planCard(n,entry,expanded)).join('')}
    ${expanded&&canAdd?button('canvasParallel',icon('Plus',16)+tr('添加方案'),'add-plan',n.id,tr('添加空白方案')):''}`
}

function planCard(n,entry,expanded){
  const {plan,index,live,label,platforms,available}=entry
  const candidate=candidatePlatforms(n,plan).length>0
  const kind=plan.unconfigured?'pending':live?'live':plan.draft||candidate?'candidate':'retired'
  const picked=selected===n.id&&index===planIndex(n)
  const version=planLetter(n,index)
  const name=`${tr('方案')} ${version} · ${planTitle(plan)}`
  const restore=!live&&!plan.draft&&!plan.abandoned&&available.length>0
  const state=stateOf(n,index)
  const title=`<div class="row plan-title">
      <span class="letter">${version}</span>
      <b class="ell grow">${escapeHTML(planTitle(plan))}</b>
      ${['wip','failed','environment','permission','assisting'].includes(state)?stateIcon(state):''}
      ${tag(label,live?'good':plan.draft?'wait':'')}
      ${restore&&!expanded?actionIcon('canvasRollback','RotateCcw',tr('回退到方案 ')+version,String(index),14):''}
    </div>`
  const platformsRow=live||((plan.draft||candidate)&&!plan.unconfigured)
    ?platformRow(n,[...new Set([...platforms,...candidatePlatforms(n,plan)])],index)
    :`<div class="ends">${platformLabel(platforms)||tr('待选择平台')}</div>`
  const subflow=subflowCard(n,plan)
  let body=title+subflow+(live||plan.draft||candidate?platformsRow:'')
  if(expanded){
    const description=plan.description.trim()||tr('待填写实现方案')
    const agent=cardAgent(n,plan)
    let action=''
    if(restore)action=button('canvasRollback',icon('RotateCcw',13)+tr('回退'),'link',String(index))
    else if(plan.unconfigured)action=button('editPlan',icon('FilePenLine',13)+tr('配置'),'link',String(index))
    else if(candidate)action=button('canvasActivate',icon('Play',14)+tr('执行'),'link',String(index))
    body=`<div class="plan-body">${title}
        <p title="${escapeHTML(description)}">${escapeHTML(description)}</p>
        <div class="plan-meta row">
          <span>${icon('Bot',14)}${escapeHTML(agent)}</span>
          <span title="${escapeHTML(n.checks.map(checkName).join(tr('、')))}">${icon('ListChecks',14)}${tr('{0} 项验收',n.checks.length)}</span>
          ${action}
        </div>
        ${subflow}${platformsRow}
      </div>${planPreview(n,index)}`
  }
  return `<div class="plan-card ${kind} ${picked?'picked':''}" data-plan="${index}" tabindex="0"
    role="button" aria-pressed="${picked}" aria-label="${escapeHTML(name)} · ${label}" title="${escapeHTML(name)} · ${platformLabel(platforms)}">
    ${body}
  </div>`
}

// Keep stored coordinates intact. Only push neighbors whose vertical spans overlap.
function spaceWideCards(){
  const nodes=[...active.nodes].sort((a,b)=>a.x-b.x)
  const pivot=nodes.findIndex(n=>frames.get(n.id).w>width)
  if(pivot===-1)return
  const placed=[frames.get(nodes[pivot].id)]
  function place(node,direction){
    const frame=frames.get(node.id)
    let x=frame.x
    for(const other of placed){
      if(frame.y+frame.h+12<=other.y||frame.y>=other.y+other.h+12)continue
      const gap=frame.w>width||other.w>width?columnGap:12
      if(direction>0){
        frame.leftLimit=Math.max(frame.leftLimit??-Infinity,other.x+other.w+columnGap)
        x=Math.max(x,other.x+other.w+gap)
      }else{
        x=Math.min(x,other.x-frame.w-gap)
      }
    }
    frame.dx+=x-frame.x
    positionCard(node)
    placed.push(frame)
  }
  for(let i=pivot+1;i<nodes.length;i++)place(nodes[i],1)
  for(let i=pivot-1;i>=0;i--)place(nodes[i],-1)
}

function revealPlan(id,adjustZoom=false){
  const frame=frames.get(id)
  const card=frame.el.querySelector('.picked')
  const available=availableCanvasWidth()
  const inset=canvasTop()
  const usableHeight=board.clientHeight-inset-16
  const preferred=adjustZoom?Math.max(.85,Math.min(view.k,1)):view.k
  const scale=Math.min(preferred,(available-32)/frame.w,Math.max(.85,usableHeight/frame.h))
  if(scale>0&&scale!==view.k){
    zoom(scale/view.k,view.x+(frame.x+frame.w/2)*view.k,view.y+(frame.y+frame.h/2)*view.k)
  }
  let top=frame.y,h=frame.h
  if(h*view.k>usableHeight){
    if(card&&(card.offsetTop+card.offsetHeight+10)*view.k>usableHeight){
      top+=card.offsetTop-10
      h=card.offsetHeight+20
    }else h=usableHeight/view.k
  }
  const x=view.x+frame.x*view.k,y=view.y+top*view.k
  view.x+=Math.max(16,Math.min(x,available-16-frame.w*view.k))-x
  view.y+=Math.max(inset,Math.min(y,inset+usableHeight-h*view.k))-y
  applyView()
}

function togglePlans(id){
  const previous=frames.get(id)
  const expand=!expandedPlans.has(id)
  if(expand)expandedPlans.add(id)
  else expandedPlans.delete(id)
  draw()
  const frame=frames.get(id)
  // Anchor the group at its previous center as the adjacent rows grow or shrink.
  view.x+=(previous.x+previous.w/2-frame.x-frame.w/2)*view.k
  view.y+=(previous.y+previous.h/2-frame.y-frame.h/2)*view.k
  if(expand)revealPlan(id,true)
  else revealNode(id)
  save()
}

function addPlan(prefill='',agent){
  const n=currentNode()
  if(n.unconfigured)return locateNode(n.id)
  const available=scope(n)
  if(!available.length)return toast(tr('请切换到开发平台'))
  modal.close()
  checkpoint()
  const source=planIndex(n)
  const base=n.plans[source].unconfigured?shownIndex(n):source
  const plan=makePlan(prefill.slice(0,20),prefill)
  const last=n.plans.length-1
  Object.assign(plan,{
    base,version:(n.plans[last].version??last)+1,agent,
    draft:true,unconfigured:true,targets:available
  })
  n.plans.push(plan)
  focused=n.plans.length-1
  tab=0
  tool='select'
  hiddenInfo=false
  multi.clear()
  expandedPlans.add(n.id)
  render()
  revealPlan(n.id,true)
  $('draftForm').elements.namedItem('title').focus({preventScroll:true})
}

// A pending plan can be removed from the middle of a group. Preserve the version
// letters used in decision records and remap all array references together.
function omitPlans(n,omit){
  const retained=[]
  const remap=new Map()
  n.plans.forEach((plan,index)=>{
    if(omit(plan))return
    remap.set(index,retained.length)
    if(index!==retained.length)plan.version??=index
    retained.push(plan)
  })
  n.live=n.live.map(i=>remap.get(i))
  for(const plan of retained){
    if(plan.base!=null)plan.base=remap.get(plan.base)
  }
  n.plans=retained
}
function removePlanDraft(){
  const n=currentNode(),plan=n.plans[focused]
  if(!plan?.unconfigured)return
  checkpoint()
  omitPlans(n,item=>item===plan)
  focused=-1
  render()
  revealNode(n.id)
  toast(tr('已删除方案草稿，可撤销恢复'))
}

function openPlanDraft(n,index){
  modal.close()
  chooseNode(n.id,index)
  revealNode(n.id)
  const form=$('draftForm')
  if(form){
    const field=n.plans[index].title.trim()?'desc':'title'
    form.elements.namedItem(field).focus({preventScroll:true})
  }
}

function inspectPlanDraft(n,{plan,index}){
  const base=plan.base??shownIndex(n)
  const choices=targets(n)
  const platforms=choices.map(t=>`<label class="check">
    <input type="checkbox" name="target" value="${t}" ${plan.targets.includes(t)?'checked':''}>${platformName(t)}</label>`)
  $('inspector').innerHTML=`<div class="inspect-head">
      <div class="between"><span class="inspect-title">${tr('方案')} ${planLetter(n,index)} ${tr('配置')}</span>
        ${actionIcon('hide','X',tr('关闭配置'))}</div>
      <div class="row node-heading">${badge(n,21)}<h2 class="grow ell">${escapeHTML(nodeLabel(n))}</h2>${tag(tr('待配置'),'wait')}</div>
    </div>
    <form id="draftForm" autocomplete="off">
      <div class="scroll stack">
        <div class="draft-note row">${icon('CloudCheck',17)}<span>${tr('基于方案')} ${planLetter(n,base)}${tr('，草稿自动保存。验收通过后切换生效版本。')}</span></div>
        ${field(tr('方案名称'),textInput('title',plan.title,tr('例如，自适应网格')))}
        ${field(tr('实现方案'),`<textarea name="desc" required maxlength="1500" placeholder="${tr('描述调整内容和需要保留的功能')}">${escapeHTML(plan.description)}</textarea>`)}
        ${field(tr('执行 Agent'),agentSelect(plan.agent,tr('沿用节点设置')))}
        <div class="col"><h3>${tr('生效范围')}</h3><div class="row">${platforms.join('')}</div></div>
        <div class="col"><h3>${tr('沿用节点验收规则')}</h3><span class="small muted">${escapeHTML(n.checks.map(checkName).join(tr('、')))}</span></div>
        <div>${figureTools(n,index)}</div>
      </div>
      <footer><div id="draftHint" role="status"></div>
        <div class="row">${actionIcon('deletePlanDraft','Trash2',tr('删除方案草稿'))}
          <button type="submit" id="completeDraft" class="btn solid grow">${icon('Check',15)}${tr('完成配置')}</button>
        </div>
      </footer>
    </form>`
  const form=$('draftForm')
  function validate(){
    const missing=[]
    if(!plan.title.trim())missing.push(tr('方案名称'))
    if(!plan.description.trim())missing.push(tr('实现方案'))
    if(!plan.targets.some(t=>choices.includes(t)))missing.push(tr('开发平台'))
    $('completeDraft').disabled=missing.length>0
    $('draftHint').textContent=missing.length?tr('还需补充')+missing.join(tr('、')):tr('完成配置后进入候选，等待验收')
    return missing.length===0
  }
  validate()
  form.addEventListener('input',event=>{
    checkpointInput(event.target)
    const fields=new FormData(form)
    plan.title=fields.get('title')
    plan.description=fields.get('desc')
    plan.agent=fields.get('agent')||undefined
    plan.targets=fields.getAll('target').map(Number)
    if(platform>=0&&plan.targets.length&&!plan.targets.includes(platform)){
      platform=-1
      shell()
      draw()
      syncComposer()
    }
    validate()
    const frame=frames.get(n.id)
    const entry=visiblePlans(n).find(p=>p.index===index)
    const card=frame.el.querySelector(`[data-plan="${index}"]`)
    if(entry&&card){
      card.outerHTML=planCard(n,entry,expandedPlans.has(n.id))
      if(frame.el.offsetHeight!==frame.h){
        draw()
        revealNode(n.id)
      }
    }else draw()
    save()
  })
  form.addEventListener('focusout',()=>{editingField=null})
  form.addEventListener('submit',event=>{
    event.preventDefault()
    if(!validate())return
    const fields={
      title:plan.title.trim(),description:plan.description.trim(),
      targets:plan.targets.filter(t=>choices.includes(t)).map(t=>platformIds()[t])
    }
    modifyWorkflow({UpdatePlan:{node:n.id,plan:plan.id,fields}},()=>{
      render()
      revealNode(n.id)
      toast(tr('已创建候选方案 ')+planLetter(n,index)+tr('，等待验收'))
    })
  })
}

function samplePreview(n,index){
  return ['LayoutGrid','Share2'].includes(n.icon)&&index<2&&n.history.some(item=>item.time.startsWith('示例')&&item.label==='方案 B 生效')
}
function validPlanImage(value){
  return typeof value==='string'&&value.length<=1500000&&/^data:image\/(png|jpeg|webp);base64,[A-Za-z0-9+/]+=*$/.test(value)
}

async function compressPlanImage(file){
  if(!['image/png','image/jpeg','image/webp'].includes(file.type))throw Error()
  const url=await new Promise((resolve,reject)=>{
    const reader=new FileReader()
    reader.onload=()=>resolve(reader.result)
    reader.onerror=reject
    reader.readAsDataURL(file)
  })
  const image=new Image()
  image.src=url
  await image.decode()
  const scale=Math.min(1,1440/Math.max(image.width,image.height))
  const canvas=document.createElement('canvas')
  canvas.width=Math.max(1,Math.round(image.width*scale))
  canvas.height=Math.max(1,Math.round(image.height*scale))
  const ctx=canvas.getContext('2d')
  ctx.fillStyle='#fff'
  ctx.fillRect(0,0,canvas.width,canvas.height)
  ctx.drawImage(image,0,0,canvas.width,canvas.height)
  const result=canvas.toDataURL('image/jpeg',.87)
  if(!validPlanImage(result))throw Error()
  return result
}

function attachPlanImage(n,index){
  const picker=$('loadPlanImage')
  const plan=n.plans[index]
  picker.value=''
  picker.onchange=async()=>{
    const file=picker.files[0]
    if(!file)return
    if(file.size>20000000)return toast(tr('请选择 20 MB 以内的图片'))
    let result
    try{result=await compressPlanImage(file)}
    catch{return toast(tr('请选择有效的 PNG、JPEG 或 WebP 图片'))}
    if(!active?.nodes.includes(n)||!n.plans.includes(plan))return toast(tr('方案已变更，请重新选择图片'))
    checkpoint()
    plan.screenshot=result
    delete plan.diagram
    refreshFigures(n)
  }
  picker.click()
}

function planFigure(node,index){
  const plan=node.plans[index]
  if(plan.diagram)return {label:diagramLabel(plan.diagram),diagram:plan.diagram}
  if(plan.screenshot)return {label:tr('方案图示'),image:plan.screenshot}
  if(samplePreview(node,index))return {label:tr('布局示意'),sample:index}
}

function figureContent(figure){
  if(figure.sample!=null)return notesMockup(figure.sample)
  const url=figure.diagram?diagramUrl(figure.diagram):figure.image
  return `<img src="${url}" alt="${escapeHTML(figure.label)}">`
}

function planPreview(node,index){
  const figure=planFigure(node,index)
  if(!figure)return ''
  return button('viewFigure',
    `<span class="preview-caption">${ell(figure.label)}${icon('Eye',14)}</span>`+figureContent(figure),
    'plan-preview',String(index),tr('查看方案 ')+planLetter(node,index)+' · '+figure.label)
}

function figureTools(node,index){
  const plan=node.plans[index]
  const exists=plan.diagram||plan.screenshot
  const label=exists?tr('替换图示'):tr('添加图示')
  const generate=plan.unconfigured?'':`<optgroup label="${tr('使用 Agent 生成')}">
    ${Object.entries(diagramKinds).map(([key,name])=>`<option value="${key}">${name}</option>`).join('')}
    </optgroup>`
  return `${planPreview(node,index)}<div class="between figure-tools">
    <label class="link figure-action">
      ${icon('Image',14)}${label}${icon('ChevronDown',12)}
      <select aria-label="${label}" data-figure="${index}">
        <option value="" disabled selected>${label}</option>
        <option value="file">${tr('从本机选择图片…')}</option>
        ${generate}
      </select>
    </label>
    ${exists?button('removeFigure',tr('移除'),'link danger',String(index),tr('移除图示')):''}
  </div>`
}

function refreshFigures(n){
  const scroll=$('inspector').querySelector('.scroll')?.scrollTop||0
  render()
  if(selected===n.id){
    const panel=$('inspector').querySelector('.scroll')
    if(panel)panel.scrollTop=scroll
    revealNode(n.id)
  }
}

function removeFigure(node,index){
  const plan=node.plans[index]
  checkpoint()
  delete plan.diagram
  delete plan.screenshot
  record(tr('移除方案图示'),planTitle(plan),node)
  refreshFigures(node)
  toast(tr('已移除，可撤销恢复'))
}

$('inspector').addEventListener('change',event=>{
  const select=event.target
  if(!select.matches('[data-figure]'))return
  const node=currentNode(),index=Number(select.dataset.figure)
  const kind=select.value
  select.value=''
  if(kind==='file')attachPlanImage(node,index)
  else prepareDiagramPrompt(node,index,kind)
})

function viewPlanFigure(node,index){
  const figure=planFigure(node,index)
  if(figure)showFigure(tr('方案 ')+planLetter(node,index)+' · '+planTitle(node.plans[index]),figure)
}

function showFigure(title,figure){
  const save=figure.diagram?`<button type="button" class="btn" id="exportDiagram">${icon('Download',14)}${tr('导出 SVG')}</button>`:''
  const zoom=figure.sample==null?`<div class="row figure-zoom">
      <button type="button" aria-label="${tr('缩小图示')}" id="shrinkFigure">${icon('Minus')}</button>
      <button type="button" title="${tr('适应窗口')}" id="fitFigure">${tr('适应窗口')}</button>
      <button type="button" aria-label="${tr('放大图示')}" id="enlargeFigure">${icon('Plus')}</button>
    </div>`:''
  dialog(title,`<div class="row figure-bar"><div class="grow">${ell(figure.label)}</div>${zoom}${save}</div>
    <div class="figure-view">${figureContent(figure)}</div>`,'',null,true)
  if(figure.diagram)$('exportDiagram').onclick=()=>exportFile(figure.diagram.title+'.svg',diagramSvg(figure.diagram))
  const image=modal.querySelector('.figure-view img')
  if(!image)return
  const pane=image.parentElement
  let scale=1
  function resize(factor){
    scale=factor?Math.max(.5,Math.min(24,scale*factor)):1
    image.style.width=scale*100+'%'
    image.style.height=scale*100+'%'
    $('fitFigure').textContent=scale===1?tr('适应窗口'):Math.round(scale*100)+'%'
    $('shrinkFigure').disabled=scale<=.5
    $('enlargeFigure').disabled=scale>=24
    pane.scrollLeft=(pane.scrollWidth-pane.clientWidth)/2
    pane.scrollTop=(pane.scrollHeight-pane.clientHeight)/2
  }
  $('enlargeFigure').onclick=()=>resize(1.5)
  $('shrinkFigure').onclick=()=>resize(1/1.5)
  $('fitFigure').onclick=()=>resize(0)
}
