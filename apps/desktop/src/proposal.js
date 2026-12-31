'use strict'

// Preview uses its own boxes. Pan and zoom reuse the canvas transform without
// changing the saved layout, node selection, or the working draft.
let previewFrames=null
let previousCamera=null
const changeLabels=localizedLabels({add:'新增',remove:'删除',update:'修改'})
const fieldNames=localizedLabels({name:'任务名',agent:'执行 Agent',solution:'实现',checks:'验收项',title:'方案名',
  worktreeMode:'Git 工作树策略',
  goal:'任务目标',requirements:'需求说明',materials:'参考资料',
  description:'实现',note:'备注',diagram:'图示',targets:'方案目标',targetRoles:'开发对象',targetDirectories:'工程目录',taskNetwork:'隔离任务联网',skills:'技能',inheritAgent:'继承执行者',
  acceptance:'验收策略',icon:'图标',unconfigured:'待配置',base:'来源',live:'生效方案'})

function changedFields(change,graph){
  const before=change.before||{},after=change.after||{}
  const format=(key,value)=>{
    if(key==='worktreeMode')return ({isolated:tr('按任务独立'),shared:tr('同仓串行共享')})[value]||tr('继承工作流')
    if(key==='targetRoles')return value?Object.entries(value).map(([id,role])=>targetName(id)+' '+tr(role)).join(tr('、')):tr('继承工作流')
    if(key==='taskNetwork')return ({inherit:tr('继承项目组'),allow:tr('允许联网'),deny:tr('限制联网')})[value]||tr('继承项目组')
    if(key==='targetDirectories')return value?Object.entries(value).map(([id,paths])=>targetName(id)+' '+paths.join(tr('、'))).join(tr('，')):tr('全部绑定目录')
    if(value==null)return tr('无')
    if(key==='targets')return value.map(i=>targetName(graph.platforms[i])).join(tr('、'))
    if(key==='checks')return value.map(checkName).join(tr('、'))
    if(Array.isArray(value))return value.join(tr('、'))
    if(typeof value==='boolean')return value?tr('是'):tr('否')
    return typeof value==='object'?JSON.stringify(value):value
  }
  return Object.entries(fieldNames).flatMap(([key,label])=>{
    if(JSON.stringify(before[key])===JSON.stringify(after[key]))return []
    if(key==='diagram'){
      const plan=getNode(change.node)?.plans.find(item=>item.id===change.plan)
      const original=before.diagram?diagramLabel(before.diagram):plan?.screenshot?tr('本地图片'):tr('无')
      return tr('图示 ')+original+' → '+(after.diagram?diagramLabel(after.diagram):tr('无'))
    }
    const value=change.action==='update'
      ?format(key,before[key])+' → '+format(key,after[key])
      :format(key,(change.after||change.before)[key])
    return label+' '+value
  }).join(tr('，'))
}

function describeChange(change,graph){
  const name=id=>graph.nodes.find(n=>n.id===id)?.name||getNode(id)?.name||tr('未命名任务')
  const action=changeLabels[change.action]
  if(change.entity==='edge')return tr('{0}依赖　',action)+name(change.from)+' → '+name(change.to)
  const subject=change.entity==='plan'?tr('方案'):tr('任务')
  const title=change.entity==='plan'?(change.after||change.before).title:''
  return tr('{0}{1}　',action,subject)+name(change.node)+(title?' · '+title:'')+'　'+changedFields(change,graph)
}

function hideProposal(){
  if(!previewFrames)return
  previewFrames=null
  board.classList.remove('previewing')
  $('proposalCanvas').replaceChildren()
  $('proposalCanvas').hidden=true
  view=previousCamera.view
  fittedView=previousCamera.fittedView
  previousCamera=null
  applyView()
}

function subflowChanges(graph){
  const changes=[]
  for(const {plans,live,...node} of graph.nodes){
    changes.push({action:'add',entity:'node',node:node.id,after:node})
    for(const plan of plans){
      changes.push({action:'add',entity:'plan',node:node.id,plan:plan.id,after:plan})
    }
  }
  for(const [from,to] of graph.edges)changes.push({action:'add',entity:'edge',from,to})
  return changes
}

function proposalNavigation(result,graph,showRemoved){
  const {subflows}=result
  if(!subflows?.length)return ''
  const total=subflows.reduce((sum,child)=>sum+child.nodes.length,0)
  const choices=[result.graph,...subflows].map(flow=>{
    const title=flow===result.graph?tr('主画布'):flow.name
    return `<option value="${escapeHTML(flow.id)}" ${flow===graph?'selected':''}>${escapeHTML(title)} · ${flow.nodes.length}</option>`
  })
  const removals=graph===result.graph&&result.changes.some(change=>change.action==='remove')
  return `<div class="proposal-nav">
    <select id="proposalFlow" aria-label="${tr('切换预览画布')}">${choices.join('')}</select>
    <span>${tr('{0} 个子工作流 · {1} 项子任务',subflows.length,total)}</span>
    ${removals?`<label><input id="proposalRemoved" type="checkbox" ${showRemoved?'checked':''}>${tr('显示移除项')}</label>`:''}
  </div>`
}

function showProposal(result){
  const subflows=result.subflows||[]
  const flowId=$('proposalFlow')?.value
  const graph=subflows.find(child=>child.id===flowId)||result.graph
  const root=graph===result.graph
  const changes=root?result.changes:subflowChanges(graph)
  const showRemoved=root&&(!subflows.length||!!$('proposalRemoved')?.checked)
  const {validation}=graph===result.graph?result:graph
  const missing=validation.unconfigured.length+validation.unconfiguredPlans.length
  const counts=Object.keys(changeLabels).map(action=>{
    const total=changes.filter(change=>change.action===action).length
    return total?`<span class="diff-${action}">${changeLabels[action]} ${total}</span>`:''
  }).join('')
  const impact=[
    missing?tr('待配置 ')+missing:'',
    validation.blocked.length?tr('阻塞下游 ')+validation.blocked.length:'',
    ...(validation.incompleteSubflows||[]).map(child=>tr('待配置 ')+child.name),
    ...taskImpact(result),
    ...validation.issues.map(issue=>issue.reason)
  ].filter(Boolean)
  $('review').innerHTML=`<h3>${tr('变更预览')}　${counts}</h3>
    ${proposalNavigation(result,graph,showRemoved)}
    <div class="change-list">
    ${impact.length?`<div class="danger">${escapeHTML(impact.join(' · '))}</div>`:''}
    ${changes.map(change=>`<div class="diff-${change.action}">${escapeHTML(describeChange(change,graph))}</div>`).join('')}
  </div>`
  for(const control of $('review').querySelectorAll('.proposal-nav select, .proposal-nav input')){
    control.onchange=()=>{
      showProposal(result)
      $(control.id)?.focus({preventScroll:true})
      fit()
    }
  }
  const entries=$('review').querySelectorAll('.change-list > [class^=diff-]')
  changes.forEach((change,index)=>{
    const diagram=change.after?.diagram
    if(!diagram||JSON.stringify(diagram)===JSON.stringify(change.before?.diagram))return
    const link=document.createElement('button')
    link.type='button'
    link.className='diagram-link'
    link.innerHTML=icon('Eye',14)+tr('预览图示')
    link.onclick=()=>showFigure(tr('图示预览 · ')+change.after.title,{diagram,label:diagramLabel(diagram)})
    entries[index].append(link)
  })
  const proposed=new Set(graph.nodes.map(n=>n.id))
  const deleted=showRemoved?active.nodes.filter(n=>!proposed.has(n.id)):[]
  const nodes=[...graph.nodes,...deleted].map(n=>({...n}))
  const removed=showRemoved?changes.filter(c=>c.entity==='edge'&&c.action==='remove').map(c=>[c.from,c.to]):[]
  const edges=[...graph.edges,...removed]
  // A reversed dependency would form a cycle if we also ranked the old edge.
  if(!root&&!edges.length){
    const columns=Math.ceil(Math.sqrt(nodes.length))
    nodes.forEach((node,index)=>{
      node.x=index%columns*(width+columnGap)
      node.y=Math.floor(index/columns)*rowPitch
    })
  }else layout({nodes,edges:levels({nodes,edges})?edges:graph.edges})
  const boxes=new Map()
  const cards=nodes.map(node=>{
    const edits=changes.filter(c=>c.node===node.id)
    const change=edits.find(c=>c.entity==='node')||edits[0]
    const action=change?.action
    const title=node.name||tr('未命名任务')
    const plan=edits.find(c=>c.entity==='plan')
    const candidate=plan?.after||plan?.before
    const detail=candidate?[candidate.title,candidate.description].filter(Boolean).join(' · '):node.plans[0]?.description||node.solution
    const child=subflows.find(flow=>flow.parent.workflow===graph.id&&flow.parent.node===node.id)
    const label=child?tr('{0} 项子任务',child.nodes.length):action?tr('{0}{1}',changeLabels[action],change.entity==='plan'?tr('方案'):tr('任务')):''
    boxes.set(node.id,{x:node.x,y:node.y,w:width,h:136,above:0,below:0,tail:0})
    return `<article class="proposal-card diff-${action||'same'}" style="left:${node.x}px;top:${node.y}px;width:${width}px">
      <div class="between">${badge(node)}<strong>${label}</strong></div>
      <h2>${escapeHTML(title)}</h2><p>${escapeHTML(detail||tr('待配置'))}</p></article>`
  })
  const rows=routingRows(boxes)
  const lines=edges.map(([from,to])=>{
    const action=changes.find(c=>c.from===from&&c.to===to)?.action||'same'
    return `<path class="wire diff-${action}" d="${curve(boxes.get(from),boxes.get(to),rows)}"/>`
  })
  hideWireInsert()
  hideCanvasMenu()
  const opening=!previewFrames
  if(opening)previousCamera={view:{...view},fittedView}
  previewFrames=boxes
  board.classList.add('previewing')
  $('proposalCanvas').innerHTML='<svg>'+lines.join('')+'</svg>'+cards.join('')
  $('proposalCanvas').hidden=false
  if(opening)fit()
}

function applyProposal(){
  const turn=turns.get(active.id)
  if(!turn?.preview||drag)return
  const {proposal,confirmation}=turn.preview
  return locked(async()=>{
    try{
      const result=await services.workflowProposal({proposal,confirmation})
      const hierarchy=!!result.subflows?.length
      turn.reviewRevision=null
      if(hierarchy){
        // Canvas undo holds a single graph. Restore this tree from its snapshot.
        clearPreview(false)
        undoStack=[]
        redoStack=[]
      }
      if(!await refreshProject(result,!hierarchy))return
      const added=result.changes.find(c=>c.entity==='node'&&c.action==='add')
      const candidate=result.changes.find(c=>c.entity==='plan'&&c.action==='add')
      const node=candidate&&getNode(candidate.node)
      const index=node?.plans.findIndex(plan=>plan.id===candidate.plan)
      if(!added&&index>=0){
        selected=node.id
        focused=index
        multi.clear()
        tab=0
        if(!visiblePlans(node).some(entry=>entry.index===index))platform=-1
        expandedPlans.add(node.id)
      }else if(added||!currentNode()){
        selected=added?.node??null
        focused=-1
        multi.clear()
      }
      if(result.changes.some(c=>c.entity==='edge'||(c.entity==='node'&&c.action==='add')))layout(active)
      render(true)
      if(!added&&index>=0)revealPlan(node.id,true)
      toast(hierarchy?tr('已应用编排，可从工作流快照恢复'):tr('已应用编排，可整体撤销'))
    }catch(error){
      turn.error=error.message||String(error)
      turn.preview=null
      if(turn.reviewRevision!=null){
        // Keep the error visible until the user retries or the revision changes.
        turn.reviewRevision=storage.revision
        turn.applyFailed=true
      }
      hideProposal()
      syncComposer()
    }
  })
}
