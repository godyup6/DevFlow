'use strict'

function swarmTask(item,flow){
  const id=item.run||item.lastAttempt?.run||item.acceptedRun
  const run=runCache.get(id)
  const last=item.lastAttempt
  const finished=item.status==='done'
  const blocked=item.run&&item.status==='blocked'
  const retry=!flow.paused&&['cancelled','failed','rejected'].includes(last?.status)
  const label=finished?tr('已通过'):item.waitingFor==='nativeHost'&&!flow.paused?tr('待宿主上线'):item.autoPending?tr('等待自动生效'):last?runNames[last.status]:run?runLabel(run):item.phase==='verify'&&item.integrationRound?tr('集成复验 ')+item.integrationRound:
    ({ready:tr('就绪'),blocked:tr('等待依赖')})[item.status]||runNames[item.status]
  const warning=last||item.expired||item.autoPaused||blocked
  const tone=warning?'danger':finished?'good':item.status==='review'?'wait':item.run?'on':''
  const agent=run?runAgent(run):item.preferredAgent
  const progress=item.progress
  const note=item.status==='waiting'?'':item.autoPaused||last?.summary||item.blockReason||progress?.summary||statusText(item.execution?.reason)
  const source=item.phase==='verify'?'independent':item.delegation?.source||item.execution?.source
  const details=[targetName(item.platform),agent,({native:tr('原生子代理'),independent:tr('独立 Agent')})[source],progress?.percent!=null?progress.percent+'%':''].filter(Boolean)
  return `<div class="swarm-task">
    <div class="col">
      <b>${escapeHTML(item.name||tr('待配置任务'))}</b>
      <small>${escapeHTML(details.join(' · '))}</small>
      ${item.execution?.fallback?`<small>${escapeHTML(item.execution.fallback)}</small>`:''}
      ${note?`<small class="${warning?'danger':''}">${escapeHTML(note)}</small>`:''}
    </div>
    ${tag(label,tone)}
    <div class="row">
      ${blocked?button('swarmUnblock',tr('解除阻塞'),'link',id):''}
      ${retry?button('swarmRetry',tr('重试'),'link',id):''}
      ${run?button('swarmDetails',tr('详情'),'link',id):''}
    </div>
  </div>`
}

function swarmCoordination(flow){
  const lines=[]
  for(const item of flow.coordination||[]){
    const supervisor=item.target&&flow.nodes.find(node=>node.run===item.target)
    const owner=item.target?tr('直属上级')+(supervisor?' · '+supervisor.name:''):
      item.binding&&item.binding!==flow.workflow?tr('上级工作流总 Agent'):tr('总 Agent')
    const label=owner+(item.provider?' · '+item.provider:'')
    const status={
      idle:item.hostUntil?tr('外部会话在线'):'',
      inbox:flow.paused?tr('已暂停'):tr('等待绑定或手动处理'),
      host:tr('外部会话处理中'),
      pending:tr('等待唤醒'),
      running:tr('协调中'),
      session:tr('已交给原会话'),
      retry:item.failures>=4?tr('等待恢复调度'):item.error?tr('等待重试'):tr('等待会话空闲')
    }[item.status]
    if(!status&&!item.last)continue
    const retry=item.status==='retry'&&item.error&&!flow.paused
    const info=[label,status,item.native?tr('可委派原生子代理'):'',item.pending?item.pending+tr(' 条待协调'):''].filter(Boolean).join(' · ')
    lines.push(`<div class="swarm-coordination">
      <div class="between"><small>${escapeHTML(info)}</small>
        ${retry?button('swarmWake',tr('立即重试'),'link',flow.workflow):''}</div>
      ${retry?`<small class="danger">${escapeHTML(item.error)}</small>`:''}
      ${item.status==='session'?deliveryActions(item.requestId,true):''}
      ${item.last?`<p>${item.last.takeover?tr('已由新会话接管 · '):''}${escapeHTML(item.last.summary)}</p>`:''}
    </div>`)
  }
  return lines.join('')
}

function swarmBranch(flow){
  const messages=flow.requests.map(message=>`<div class="swarm-request between">
    <div><b>${message.kind==='conflict'?tr('冲突'):tr('待决策')} · ${escapeHTML(message.sender)}</b>
      <p>${escapeHTML(message.summary)}</p></div>
    ${button('swarmRespond',tr('处理'),'link',message.id)}
  </div>`)
  const coordination=swarmCoordination(flow)
  const subtitle=[flow.sourcePolicy&&sourcePolicies[flow.sourcePolicy],flow.mainAgent&&!coordination?tr('总 Agent · ')+flow.mainAgent:'',flow.unread?flow.unread+tr(' 条未读'):'',
    flow.paused?flow.pauseReason:''].filter(Boolean).join('　')
  return `<section class="swarm-branch box">
    <div class="between">
      <div><h3>${escapeHTML(flow.name)}</h3>${subtitle?`<small>${escapeHTML(subtitle)}</small>`:''}</div>
      ${flow.parent?button('swarmFlow',tr('进入子工作流'),'link',flow.workflow):''}
    </div>
    ${coordination}
    ${messages.join('')}
    ${flow.nodes.map(item=>swarmTask(item,flow)).join('')||`<p>${tr('还没有任务')}</p>`}
  </section>`
}

function swarmMarkup(report){
  const paused=report.workflows[0].paused
  const labels={complete:tr('全部通过'),running:tr('进行中'),paused:tr('调度已暂停'),attention:tr('待处理')}
  const controls=paused?button('swarmControl',tr('恢复全部'),'btn solid','resume'):
    button('swarmControl',tr('暂停全部'),'btn','pause',tr('暂停当前工作流与所有子工作流的调度，已领取任务可继续提交'))
  return `<div class="between swarm-overview">
    <div class="col">
      <b>${report.done} / ${report.total} ${tr('项已通过')}</b>
      <small>${labels[report.stage]} · ${report.active} ${tr('项在途 ·')} ${report.unread} ${tr('条未读')}</small>
    </div>
    <div class="row">
      ${!report.complete||paused?controls:''}
      ${report.active||paused?button('swarmControl',tr('取消全部'),'btn danger','cancel'):''}
    </div>
  </div>
  <progress max="${report.total||1}" value="${report.done}" aria-label="${tr('验收进度')}"></progress>
  ${report.workflows.map(swarmBranch).join('')}`
}

async function refreshSwarm(panel){
  if(panel.loading||storage.busy)return
  panel.loading=true
  try{
    const report=await services.swarmStatus({project:data.groupId,workflow:active.id})
    await syncRuns()
    if(!panel.isConnected||!modal.open||storage.busy)return
    const markup=swarmMarkup(report)
    if(panel.markup!==markup){
      panel.innerHTML=markup
      panel.markup=markup
      pendingRunDraw=true
    }
    panel.report=report
    $('error').textContent=''
  }catch(error){
    if(panel.isConnected&&modal.open)fail(error.message||tr('读取协作进度失败'))
  }finally{panel.loading=false}
}

function showSwarm(){
  dialog(tr('Swarm 协作'), `<div id="swarm-panel" class="stack">${tr('正在读取任务进度…')}</div>`,'',null,true)
  return refreshSwarm($('swarm-panel'))
}

async function updateSwarm(operation){
  await locked(async()=>{
    const result=await operation()
    await syncRuns()
    pendingRunDraw=true
    if(result.stopping?.length)toast(tr('正在等待执行进程停止'))
    if(result.dispatchError)toast(result.dispatchError)
    modal.close()
  })
  if(!modal.open)await showSwarm()
}

function controlSwarm(action){
  const panel=$('swarm-panel')
  const request={project:data.groupId,requestId:uid(),workflow:active.id,action}
  const apply=()=>updateSwarm(()=>services.controlSwarm(request))
  if(action!=='cancel')return apply()
  const {active:count}=panel.report
  dialog(tr('取消全部在途任务'),`<p>${tr('取消「')}${escapeHTML(active.name)}${tr('」与所有子工作流的在途任务（当前')} ${count} ${tr('项），并清除等待恢复的调度。已领取的任务将失去执行权限。已验收的结果和运行记录会保留。')}</p>`,tr('确认取消全部'),apply)
}

function openSwarmRun(id){
  const run=runCache.get(id)
  if(!run)return toast(tr('运行记录已更新，请刷新'))
  const flow=data.flows.find(f=>f.id===run.workflow)
  if(!flow)return toast(tr('工作流已变更，请重新加载'))
  if(flow!==active)switchFlow(flow)
  runDetails(run)
}

function recoverSwarmTask(id,retry){
  const run=runCache.get(id)
  if(!run)return toast(tr('运行记录已更新，请刷新'))
  const request={project:data.groupId,requestId:uid(),run:id}
  const title=retry?tr('重试任务'):tr('解除阻塞')
  const reason=run.blockReason||run.result?.verification?.summary||run.result?.summary||runLabel(run)
  dialog(title,`<h3>${escapeHTML(run.nodeName)}</h3><p>${escapeHTML(reason)}</p>
    ${field(retry?tr('补充执行指令'):tr('解决方式'),`<textarea name="note" rows="3" maxlength="1000" ${retry?'':'required'}></textarea>`)}`,title,
    form=>updateSwarm(()=>{
      const note=form.get('note').trim()
      return retry?services.retryRun({...request,instruction:note}):services.unblockRun({...request,note})
    }))
}

function respondSwarm(id){
  const flow=$('swarm-panel').report.workflows.find(f=>f.requests.some(m=>m.id===id))
  const message=flow.requests.find(m=>m.id===id)
  const request={project:data.groupId,workflow:flow.workflow,message:id,requestId:uid()}
  dialog(tr('处理')+(message.kind==='conflict'?tr('冲突'):tr('决策')),`<h3>${escapeHTML(message.sender)}</h3>
    <p>${escapeHTML(message.summary)}</p>
    ${field(tr('回复 Agent，留空仅标为已读'),'<textarea name="note" rows="3" maxlength="1000"></textarea>')}`,
    tr('确认处理'),form=>updateSwarm(()=>services.respondSwarm({...request,reply:form.get('note').trim()||null})))
}
