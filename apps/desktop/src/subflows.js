'use strict'

const expandedSubflows = new Set()

function exportWorkflowTree(){
  function exportGraph(graph){
    const category=flowCategory(graph)
    return {...graph,version:1,categoryId:category.id,categoryRule:category.rule}
  }
  const root=exportGraph(snapshotOf())
  delete root.parent
  const descendants=data.flows.filter(flow=>flow!==active&&flowPath(flow).includes(active))
  if(descendants.length){
    descendants.sort((a,b)=>flowPath(a).length-flowPath(b).length)
    root.subflows=descendants.map(({snapshots,mainAgent,...graph})=>exportGraph(graph))
    if(active.parent)root.maxSubflowDepth=flowPath(active)[0].maxSubflowDepth??3
  }
  return root
}

function flowPath(flow){
  const path=[]
  while(flow){
    path.unshift(flow)
    flow=flow.parent&&data.flows.find(item=>item.id===flow.parent.workflow)
  }
  return path
}

function subflowOf(node,plan,owner=active){
  return data.flows.find(flow=>flow.parent?.workflow===owner.id&&
    flow.parent.node===node.id&&flow.parent.plan===plan.id)
}

function subflowTrail(path){
  if(path.length<2)return ''
  const links=path.slice(0,-1).map(flow=>
    button('ancestor',ell(flow.name),'',flow.id,tr('返回 ')+flow.name)+icon('ChevronRight',13)
  )
  return `<nav class="flow-path" aria-label="${tr('上级工作流')}">`+links.join('')+'</nav>'
}

function returnToFlow(id){
  const path=flowPath(active)
  const index=path.findIndex(flow=>flow.id===id)
  if(index<0||index===path.length-1)return
  const {node,plan}=path[index+1].parent
  switchFlow(path[index])
  const owner=getNode(node)
  if(owner)chooseNode(node,owner.plans.findIndex(entry=>entry.id===plan))
}

function parentScope(flow){
  if(!flow?.parent)return null
  const link=flow.parent
  const owner=data.flows.find(item=>item.id===link.workflow)
  const task=owner.nodes.find(item=>item.id===link.node)
  const plan=task.plans.find(item=>item.id===link.plan)
  const roles=flow.platforms.map((id,i)=>{
    const role=task.targetRoles?(task.targetRoles[id]??'跳过'):owner.roles[i]
    return role==='开发'&&!plan.targets.includes(i)?'跳过':role
  })
  const shared=task.targetRoles?(task.targetRoles.shared??'跳过'):'开发'
  return {roles,shared,directories:task.targetDirectories??{}}
}

function participatesInFlow(flow,i){
  while(flow.parent){
    const link=flow.parent
    flow=data.flows.find(item=>item.id===link.workflow)
    const task=flow?.nodes.find(node=>node.id===link.node)
    const index=task?.plans.findIndex(plan=>plan.id===link.plan)
    const plan=task?.plans[index]
    if(!plan||!plan.targets.includes(i)||plan.abandoned)return false
    if(!plan.draft&&task.live[i]!==index&&!plan.pendingTargets?.includes(i))return false
  }
  return true
}

function childState(flow,node,participants){
  const states=[]
  const nested=new Map()
  for(const i of participants){
    const id=flow.platforms[i]
    const role=node.targetRoles?node.targetRoles[id]:flow.roles[i]
    if(role!=='开发')continue
    if(node.unconfigured)return 'unconfigured'
    const run=openRuns.get([flow.id,node.id,id].join('/'))
    const plan=node.plans[node.live[i]]
    const child=plan&&subflowOf(node,plan,flow)
    if((!run||run.status==='waiting')&&child){
      if(!nested.has(child.id))nested.set(child.id,subflowProgress(child))
      const progress=nested.get(child.id)
      if(progress.states.includes('blocked'))states.push('blocked')
      else if(progress.states.includes('wip'))states.push('wip')
      else states.push(progress.complete&&!run?node.states[i]:'waiting')
    }
    else if(!run)states.push(node.states[i])
    else if(run.status==='review')states.push('verify')
    else if(run.status==='waiting')states.push('waiting')
    else if(run.status==='blocked'||run.workflowPaused)states.push('blocked')
    else states.push(run.status==='claimed'&&!expiredRun(run)?'wip':'queued')
  }
  if(!states.length)return 'skipped'
  return ['blocked','wip','verify','queued','waiting','ready'].find(s=>states.includes(s))||'done'
}

function subflowProgress(flow){
  const participants=indices(flow.platforms).filter(i=>participatesInFlow(flow,i))
  const states=flow.nodes.map(node=>childState(flow,node,participants))
  const total=states.filter(state=>state!=='skipped').length
  const done=states.filter(state=>state==='done').length
  const complete=done===total&&flow.nodes.some(node=>!node.unconfigured)
  const status=!total?(states.length?tr('未参与'):tr('空白画布')):done===total?tr('已完成'):states.includes('wip')?tr('执行中'):
    states.includes('blocked')?tr('有阻塞'):states.includes('unconfigured')?tr('待配置'):''
  return {states,total,done,status,complete}
}

function subflowAction(node,index,menu=false){
  const plan=node.plans[index]
  if(!plan||plan.unconfigured)return ''
  const child=subflowOf(node,plan)
  const style=menu?'':'link subflow-action'
  if(child){
    const {done,total}=subflowProgress(child)
    return button('enterSubflow',icon('Workflow',15)+tr('进入子工作流')+(total?' · '+done+'/'+total:''),style,child.id)
  }
  const executable=scope(node).some(i=>node.live[i]===index||plan.targets.includes(i)&&(plan.draft||plan.pendingTargets?.includes(i)))
  if(plan.abandoned||!executable)return ''
  return button('newSubflow',icon('Workflow',15)+tr('创建子工作流'),style,String(index))
}

function waitingSubflows(){
  const waiting=[]
  for(const node of active.nodes){
    if(node.unconfigured)continue
    const plans=new Set(scope(node).map(i=>node.live[i]))
    for(const index of plans){
      const child=subflowOf(node,node.plans[index])
      if(!child)continue
      const {done,total,complete}=subflowProgress(child)
      if(complete)continue
      waiting.push('<div class="between box"><div class="grow">'+ell(child.name)+
        '<small class="muted">'+done+' / '+total+'</small></div>'+
        button('enterSubflow',tr('进入子工作流'),'btn',child.id)+'</div>')
    }
  }
  return waiting.join('')
}

function subflowCard(node,plan){
  const child=subflowOf(node,plan)
  if(!child)return ''
  const {states,total,done,status}=subflowProgress(child)
  const expanded=expandedSubflows.has(child.id)
  const toggle=states.length?actionIcon('toggleSubflow',expanded?'ChevronDown':'ChevronRight',
    (expanded?tr('收起'):tr('展开'))+tr('子任务'),child.id,14):''
  const count=total?done+' / '+total:''
  const open=button('enterSubflow',icon('Workflow',14)+tr('子工作流')+
    '<span class="grow ell">'+status+'</span>'+count,'subflow-open',child.id,tr('进入 ')+child.name)
  const rows=expanded?child.nodes.map((task,i)=>{
    const label=task.name.trim()||tr('待配置任务')
    return button('childTask',stateIcon(states[i])+ell(label),'child-task',JSON.stringify([child.id,task.id]),
      label+' · '+labelState[states[i]])
  }).join(''):''
  return '<div class="subflow-block"><div class="row">'+toggle+open+'</div>'+rows+'</div>'
}

function enterSubflow(id,nodeId){
  const child=data.flows.find(flow=>flow.id===id&&flow.parent?.workflow===active.id)
  if(!child)return
  rememberProjectView()
  switchFlow(child)
  if(nodeId&&getNode(nodeId)){
    chooseNode(nodeId)
    revealNode(nodeId)
  }
}

function createSubflow(node,index){
  const plan=node.plans[index]
  if(!plan||plan.unconfigured||plan.abandoned)return
  const parent={workflow:active.id,node:node.id,plan:plan.id}
  const name=(node.name+tr(' · 方案 ')+planLetter(node,index)).slice(0,72)
  const roles=targets(node).filter(i=>participatesInFlow(active,i)&&plan.targets.includes(i)&&
    (plan.draft||node.live[i]===index||plan.pendingTargets?.includes(i)))
  dialog(tr('创建子工作流'),
    field(tr('工作流名称'),textInput('name',name))+
    `<p class="note">${tr('关联「')}`+escapeHTML(node.name)+tr('」的方案 ')+planLetter(node,index)+
    tr('，继承 ')+escapeHTML(platformLabel(roles))+` ${tr('的开发范围。子任务全部通过后，父任务进入集成验收。')}</p>`,
    tr('创建并进入'),form=>{
      const definition={name:form.get('name').trim(),nodes:[]}
      applyEdit({Subflow:{parent,definition}},result=>{
        modal.close()
        enterSubflow(result.workflow)
        focusPrompt()
      })
    })
}
