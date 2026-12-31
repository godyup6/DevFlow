'use strict'

const providerNames=localizedLabels({codex:'Codex',claude:'Claude Code',antigravity:'Antigravity',custom:'自定义 Agent'})
const executionModes=localizedLabels({smart:'智能选择',cli:'CLI 主动唤起',listener:'常驻监听',manual:'手动接手',session:'原会话执行'})
const sessionPolicies=localizedLabels({smart:'智能继承',new:'独立会话',upstream:'延续上游会话',fixed:'固定会话',context:'仅继承任务上下文'})

function executionLabel(execution,includeAgent=false){
  const mode=execution.mode==='native'?tr('原生子代理'):executionModes[execution.mode]||tr('正在分配')
  const source=execution.source==='independent'?tr('独立 Agent'):''
  return [source,mode,includeAgent&&execution.agent,statusText(execution.fallback),statusText(execution.reason)].filter(Boolean).join(' · ')
}

const defaultNotifications=['failed','review']
const notificationLabels=localizedLabels({failed:'执行失败',review:'待验收',intervention:'阻塞、退回或自动生效暂停',accepted:'验收通过'})
function notificationEnabled(settings,event){
  const events=settings?.notifications??defaultNotifications
  return events.includes(event)||(['review','intervention'].includes(event)&&events.includes('attention'))
}

function agentSettings(config,groupId){
  return Object.entries(providerNames).map(([id,name])=>{
    const settings=config.agents?.[id]||{}
    const path=groupInput(id+'Path',settings.path,id==='custom'?tr('填写适配器的绝对路径'):tr('留空自动查找'))
    const timeout=`<input type="number" min="1" max="86400" name="${id}Timeout" value="${escapeHTML(settings.timeoutSeconds??3600)}">`
    return `<section class="box col agent-setting" data-group="${escapeHTML(groupId||'')}">
      <div class="between"><b>${name}</b>
        <label class="check"><input type="checkbox" name="${id}Enabled" ${settings.enabled===false?'':'checked'}>${tr('启用 CLI')}</label>
      </div>
      <div class="agent-options">${field(tr('可执行文件'),path)}${field(tr('超时（秒）'),timeout)}</div>
      ${id==='codex'?`<label class="check"><input type="checkbox" name="codexNetwork" ${settings.taskNetworkAccess?'checked':''}>${tr('允许本项目组的隔离任务联网')}</label>
        <small class="muted">${tr('开启后，Codex CLI 可在隔离工作区内访问网络，用于依赖安装、本地预览和测试。')}</small>`:''}
      ${id!=='custom'?`<div class="col"><b>${tr('普通工作流 · 通知')} ${name} ${tr('总会话')}</b>
          <div class="row">${Object.entries(notificationLabels).map(([event,label])=>
            `<label class="check"><input type="checkbox" name="${id}Notice" value="${event}" ${notificationEnabled(settings,event)?'checked':''}>${label}</label>`).join('')}</div>
        </div>`:''}
      ${id==='custom'?`<details class="project-rules">
        <summary>${tr('输入输出与会话配置')}</summary>
        <p class="note">${tr('留空使用文本提示和单行 JSON 报告。可通过 JSON 设置参数、输入、输出、成功退出码和会话续接参数。envFrom 将宿主环境变量映射到 Agent，右侧填写来源变量名。')}</p>
        ${groupText('customAdapter',settings.adapter?JSON.stringify(settings.adapter,null,2):'','{"args":["run"],"input":"json","output":"jsonl","envFrom":{"API_KEY":"MY_API_KEY"},"successCodes":[0],"resumeArgs":["--resume","{sessionId}"]}')}
      </details>`:''}
      <small class="muted" id="${id}Detection" role="status"></small>
      ${id==='custom'?'':`<div class="row">
        <button type="button" class="link" data-native-action="doctor" data-provider="${id}">${tr('检测原会话')}</button>
        <button type="button" class="link" data-native-action="install" data-provider="${id}">${tr('配置')} ${id==='claude'?tr('Skill 与注册 Hook'):id==='antigravity'?tr('Skill 与 Sidecar'):'Skill'}</button>
        <button type="button" class="link" data-native-action="updateSkill" data-provider="${id}" hidden>${tr('备份并更新 Skill')}</button>
        <button type="button" class="link" data-native-action="remove" data-provider="${id}">${tr('移除本机集成')}</button>
      </div><small role="status" class="muted native-status"></small>`}
    </section>`
  }).join('')
}

function readAgentSettings(form){
  const entries={}
  for(const id of Object.keys(providerNames)){
    const path=form.get(id+'Path').trim()
    const timeoutSeconds=Number(form.get(id+'Timeout'))
    if(!Number.isInteger(timeoutSeconds)||timeoutSeconds<1||timeoutSeconds>86400)throw Error(providerNames[id]+tr(' 的超时范围为 1 至 86400 秒'))
    entries[id]={path,timeoutSeconds,enabled:form.has(id+'Enabled')}
    const notices=form.getAll(id+'Notice')
    if(id!=='custom'&&notices.join(',')!==defaultNotifications.join(','))entries[id].notifications=notices
  }
  if(form.has('codexNetwork'))entries.codex.taskNetworkAccess=true
  const raw=form.get('customAdapter')?.trim()
  if(raw){
    let adapter
    try{adapter=JSON.parse(raw)}catch{throw Error(tr('自定义 Agent 的协议配置 JSON 格式错误'))}
    if(!adapter||typeof adapter!=='object'||Array.isArray(adapter))throw Error(tr('自定义 Agent 的协议配置需填写 JSON 对象'))
    entries.custom.adapter=adapter
  }
  return entries
}

async function checkAgents(form){
  const button=form.querySelector('[data-group-tool="detect"]')
  if(button.disabled)return
  const agents=readAgentSettings(new FormData(form))
  button.disabled=true
  button.textContent=tr('检测中…')
  try{
    const results=await services.detectAgents({config:{agents}})
    if(!form.isConnected||!modal.open)return
    for(const {provider,capabilities:c} of results){
      const output=form.querySelector('#'+provider+'Detection')
      const labels=[statusText(c.reason)]
      if(c.version)labels.push(c.version)
      if(c.resume)labels.push(tr('可用 CLI 续接'))
      if(c.fork)labels.push(tr('支持分支'))
      if(c.remote)labels.push('Exec Remote')
      if(provider!=='custom')labels.push(c.desktopResume?tr('支持桌面续接'):c.desktop?tr('已安装桌面端'):tr('未检测到桌面端'))
      if(c.path)labels.push(c.path)
      output.textContent=labels.join(' · ')
      if(provider==='codex'&&c.status!=='disabled'){
        output.textContent+='\n'+(c.queue?['Queue',c.queue.version,c.queue.resume?tr('可请求唤醒'):tr('手动唤醒'),c.queue.remote?'Exec Remote':'',c.queue.path].filter(Boolean).join(' · '):tr('未检测到 Queue 投递能力'))
      }
    }
  }finally{
    button.disabled=false
    button.textContent=tr('重新检测')
  }
}

function executionFields(run,parallel=false,allowHuman=false){
  const previous=run?.execution?.request
  const modes={...executionModes}
  const reviewer=({codex:'codex',claude:'claude','claude code':'claude',antigravity:'antigravity',agy:'antigravity'})[run?.preferredAgent?.trim().toLowerCase()]
  if(parallel||run?.phase==='verify'&&!reviewer)delete modes.session
  function options(name,values,selected){
    return `<select name="${name}">${Object.entries(values).map(([id,label])=>
      `<option value="${id}" ${id===selected?'selected':''}>${label}</option>`).join('')}</select>`
  }
  if(run?.phase==='verify'){
    return `<section class="col execution-fields">
      ${field(tr('执行方式'),options('executionMode',modes,previous?.mode||'smart'))}
      <input type="hidden" name="sessionPolicy" value="new">
      ${modes.session?`<input type="hidden" name="reviewProvider" value="${reviewer}">${field(tr('验收会话 ID'),groupInput('sessionId',previous?.sessionId,tr('指定原会话时填写独立验收会话')))}${sessionPicker()}`:''}
      <small class="muted">${escapeHTML(run.preferredAgent)} ${tr('· 独立验收会话')}</small>
    </section>`
  }
  const providers={'':tr('按节点与平台设置'),...providerNames}
  const source=run?run.sourcePolicy:active.enhancement==='swarm'?effectiveSourcePolicy(active):null
  const nativeOnly=source==='native-only'
  const channels=nativeOnly?{smart:tr('等待原生子代理委派')}:
    allowHuman?{...modes,human:tr('我来开发')}:modes
  const policies={...sessionPolicies}
  if(parallel||nativeOnly)delete policies.fixed
  const hint={
    smart:tr('智能选择依次匹配空闲监听器、在线原生宿主和本机 CLI。'),
    'prefer-native':tr('智能选择先匹配原生宿主，缺少时转给独立 Agent。'),
    'prefer-independent':tr('智能选择先匹配监听器和本机 CLI，缺少时转给在线原生宿主。'),
    'native-only':tr('请由总 Agent 创建原生子代理并委派，宿主离线时任务保留在队列中。'),
    'independent-only':tr('通过独立 Agent 执行，可使用监听器、本机 CLI 或手动接手。')
  }[source]||tr('智能选择优先交给空闲监听器，其次调用本机 CLI。无法自动执行时等待手动接手。')
  return `<section class="col execution-fields">
    <div class="two">${field(tr('执行方式'),options('executionMode',channels,previous?.mode||'smart'))}
    ${field(tr('执行 Agent'),options('provider',providers,previous?.provider||''))}</div>
    ${nativeOnly?'<input type="hidden" name="sessionPolicy" value="new">':`<div class="two">${field(tr('会话策略'),options('sessionPolicy',policies,previous?.sessionPolicy||'smart'))}
    ${parallel?'':field(tr('原生会话 ID'),groupInput('sessionId',previous?.sessionId,tr('指定原会话或固定会话时填写')))}</div>`}
    ${parallel||nativeOnly?'':sessionPicker()}
    <small class="muted">${hint}</small>
    ${allowHuman?`<small class="muted personal-hint">${tr('选择一个平台，创建后直接领取。可在执行记录中交付或交给 Agent。')}</small>`:''}
  </section>`
}

function sessionPicker(){
  return `<details class="native-picker col">
    <summary>${tr('查找已有会话')}</summary>
    <div class="row">
      <input type="search" placeholder="${tr('搜索名称、目录或会话 ID')}" aria-label="${tr('搜索会话')}">
      <label class="check"><input type="checkbox" data-all-sessions>${tr('全部项目')}</label>
      <button type="button" class="link" data-refresh-sessions>${tr('刷新')}</button>
    </div>
    <div class="col session-options"></div>
  </details>`
}

function pickerProvider(section){
  return section.querySelector('[name="assist-provider"],[name="mainProvider"],[name="provider"],[name="reviewProvider"]')?.value
}

async function loadNativeSessions(picker){
  const section=picker.closest('#mainAgentFields,.execution-fields,.verify-session')
  const provider=pickerProvider(section)
  const group=data.groupId
  const options=picker.querySelector('.session-options')
  const search=picker.querySelector('input')
  const token=Symbol()
  picker.loadingToken=token
  if(!provider||provider==='custom'){
    options.textContent=tr('请选择 Codex、Claude Code 或 Antigravity')
    return
  }
  options.textContent=tr('正在查找会话…')
  try{
    const {sessions,warning}=await services.nativeSessions({action:'list',provider,group})
    if(!section.isConnected||picker.loadingToken!==token||group!==data.groupId)return
    const labels={idle:tr('空闲'),running:tr('执行中'),busy:tr('忙碌'),cancelling:tr('取消中'),scope_changed:tr('环境已变化'),ambiguous:tr('同一会话存在多个进程')}
    const all=picker.querySelector('[data-all-sessions]')
    all.checked=!sessions.some(s=>s.inProject)
    const render=()=>{
      const term=search.value.trim().toLowerCase()
      const matches=sessions.filter(s=>(all.checked||s.inProject)&&[s.title,s.cwd,s.sessionId,s.projectId,s.environmentId]
        .some(v=>v?.toLowerCase().includes(term)))
      options.replaceChildren()
      if(!matches.length)options.textContent=statusText(warning)||tr('未找到匹配会话，可手动填写 ID')
      for(const session of matches){
        const row=document.createElement('div')
        row.className='between'
        const select=document.createElement('button')
        select.type='button'
        select.className='link native-option'
        select.disabled=['scope_changed','ambiguous'].includes(session.status)
        const status=({refuse:tr('拒收'),hold:tr('暂缓接收')})[session.inbound]||labels[session.status]||tr('状态未知')
        const location=session.cwd||[session.projectId,session.environmentId].filter(Boolean).join(' / ')
        select.textContent=[session.title||session.sessionId.slice(0,12),status,session.entrypoint,session.version,location,session.sessionId].filter(Boolean).join(' · ')
        select.onclick=()=>{
          if(pickerProvider(section)!==provider||data.groupId!==group)return
          section.querySelector('[name="assist-id"],[name="mainId"],[name="sessionId"]').value=session.sessionId
          const cwd=section.querySelector('[name="assist-cwd"],[name="mainCwd"]')
          if(cwd){
            const source=section.querySelector('[name="mainSource"]')
            if(source)source.value=session.source
            const dirs=[...new Set((projectConfig.bindings||[]).map(item=>item.directory).filter(Boolean))]
            cwd.value=session.cwd||(dirs.length===1?dirs[0]:'')
          }else{
            const mode=section.querySelector('[name="executionMode"]')
            mode.value='session'
            mode.dispatchEvent(new Event('change',{bubbles:true}))
          }
          picker.open=false
        }
        row.append(select)
        if(provider==='antigravity'&&(session.available||session.asUser)){
          const label=document.createElement('label')
          label.className='check'
          const box=document.createElement('input')
          box.type='checkbox'
          box.checked=!!session.asUser
          box.onchange=async()=>{
            box.disabled=true
            try{
              await services.nativeSessions({provider,action:box.checked?'allow':'revoke',group,sessionId:session.sessionId})
              session.asUser=box.checked
            }catch(error){box.checked=!box.checked;toast(error.message||String(error))}
            finally{box.disabled=false}
          }
          label.append(box,tr('以用户身份通知'))
          label.title=tr('仅对当前项目组与此会话生效。启用后自动领取通知将记录为用户消息。')
          row.append(label)
        }
        options.append(row)
      }
    }
    all.onchange=render
    search.oninput=render
    render()
  }catch(error){options.textContent=error.message||String(error)}
}

document.addEventListener('toggle',event=>{
  if(event.target.matches?.('.native-picker[open]'))loadNativeSessions(event.target)
},true)

document.addEventListener('click',async event=>{
  const refresh=event.target.closest('[data-refresh-sessions]')
  if(refresh)return loadNativeSessions(refresh.closest('details'))
  const button=event.target.closest('[data-native-action]')
  if(!button)return
  const {nativeAction:action,provider}=button.dataset
  const status=button.closest('section').querySelector('.native-status')
  button.disabled=true
  try{
    const group=button.closest('section').dataset.group||null
    const result=await services.nativeSessions({provider,action,group})
    const integration=result.integration||result
    const update=button.closest('section').querySelector('[data-native-action="updateSkill"]')
    update.hidden=!(integration.skill&&!integration.skillCurrent)
    status.textContent=[
      result.desktopVersion&&tr('桌面端 ')+result.desktopVersion,
      result.support==='experimental'?tr('原会话投递 · 实验性'):'',
      integration.skill?'Skill '+(integration.skillVersion||tr('旧版'))+'（'+(integration.skillSource==='directory'?tr('本地目录'):tr('软链接'))+'）':tr('Skill 未配置'),
      integration.skill&&!integration.skillCurrent&&tr('与内置 ')+integration.bundledVersion+tr(' 有差异'),
      integration.backup&&tr('已备份到 ')+integration.backup,
      provider==='antigravity'?(integration.sidecar?tr('已配置 Sidecar，请在宿主中启用'):tr('Sidecar 未配置')):'',
      provider==='codex'&&result.queue?tr('Queue 可用'):result.readySessions!=null?tr('空闲 ')+result.readySessions+tr(' 个，忙碌 ')+result.busySessions+tr(' 个'):'',
      result.enabled===false?tr('已停用'):'',
      result.receipts&&tr('本项目组已签收 ')+result.receipts.received+tr(' 次，待签收 ')+result.receipts.awaitingReceipt+tr(' 次'),
      statusText(result.warning)
    ].filter(Boolean).join(' · ')
  }catch(error){status.textContent=error.message||String(error)}
  finally{button.disabled=false}
})

document.addEventListener('change',event=>{
  if(event.target.name==='assist-provider'){
    const section=event.target.closest('.verify-session')
    section.querySelector('[name="assist-id"]').value=''
    section.querySelector('[name="assist-cwd"]').value=''
    const picker=section.querySelector('.native-picker')
    if(picker.open)loadNativeSessions(picker)
    return
  }
  if(!['provider','mainProvider','executionMode'].includes(event.target.name))return
  const section=event.target.closest('#mainAgentFields,.execution-fields')
  if(!section)return
  const main=section.id==='mainAgentFields'
  const mode=section.querySelector('[name="executionMode"]')
  const input=section.querySelector('[name="mainId"],[name="sessionId"]')
  if(!input)return
  if(event.target.name==='executionMode'){
    const fixed=mode.value==='session'
    const policy=section.querySelector('select[name="sessionPolicy"]')
    if(policy){
      if(fixed&&!policy.disabled){policy.dataset.before=policy.value;policy.value='fixed'}
      if(!fixed&&policy.disabled)policy.value=policy.dataset.before
      policy.disabled=fixed
    }
    if(!fixed)return
    const provider=section.querySelector('select[name="provider"]')
    if(provider&&(!provider.value||provider.value==='custom'))provider.value=active.mainAgent?.provider==='custom'?'codex':active.mainAgent?.provider||'codex'
    if(provider&&!input.value&&active.mainAgent?.provider===provider.value)input.value=active.mainAgent.sessionId
    input.select()
  }else{
    input.value=''
    if(main)section.querySelector('[name="mainSource"]').value='desktop'
  }
  const picker=section.querySelector('.native-picker')
  if(picker?.open)loadNativeSessions(picker)
})

function readExecution(form){
  const mode=form.get('executionMode')
  if(mode==='human')return {mode}
  const provider=mode==='session'?(form.get('reviewProvider')||form.get('provider')):form.get('provider')||null
  if(mode==='session'&&(!provider||provider==='custom'))return fail(tr('请选择支持原会话的 Agent'))
  const sessionPolicy=mode==='session'?'fixed':form.get('sessionPolicy')
  const sessionId=sessionPolicy==='fixed'?form.get('sessionId')?.trim()||null:null
  if(sessionPolicy==='fixed'&&!sessionId)return fail(tr('请填写原生会话 ID'))
  if(sessionPolicy==='fixed'&&form.getAll('target').length+form.getAll('later').length>1)return fail(tr('固定会话时请只选择一项任务'))
  return {mode,provider,sessionPolicy,sessionId}
}

function delegateRun(run){
  dialog(tr('执行或转派任务'),`<h3>${escapeHTML(runPlatform(run)+' · '+run.nodeName)}</h3>
    ${executionFields(run)}`,tr('确认调度'),form=>{
    const execution=readExecution(form)
    if(!execution)return
    locked(async()=>{
      const result=await services.executeAgent({run:run.run,execution})
      await syncRuns()
      finish(statusText(result.execution.reason)||executionModes[result.execution.mode])
      await runDetails(runCache.get(run.run))
    })
  })
}

function executionMessage(created){
  if(created.some(run=>run.status==='waiting')){
    const children=created.flatMap(run=>run.children||[])
    const issue=children.find(run=>run.dispatchError)
    if(issue)return statusText(issue.dispatchError)
    return children.length?tr('已创建 ')+children.length+tr(' 项子任务，验收通过后自动集成'):tr('正在等待子工作流验收')
  }
  const issue=created.find(r=>r.dispatchError||r.execution?.mode==='manual'&&r.execution.reason)
  if(issue)return statusText(issue.dispatchError)||tr('等待手动接手 · ')+statusText(issue.execution.reason)
  const native=created.filter(run=>run.execution?.mode==='native').length
  if(native)return tr('已创建 ')+created.length+tr(' 项任务，')+native+tr(' 项等待原生子代理委派')
  const waiting=created.filter(run=>run.waitingFor).length
  if(waiting)return tr('已创建 ')+created.length+tr(' 项任务，')+waiting+tr(' 项排队中')
  return tr('已创建 ')+created.length+tr(' 项任务')
}

async function openClaude(run){
  try{
    const {prompt}=await services.runContext({run})
    await copyAgentText(tr('任务指令，请在 Claude Code 中粘贴'),prompt)
    await services.openRunSession({run,target:'claude',sequence:null})
  }catch(e){sessionNotice(e.message||tr('打开 Claude 失败，请复制任务上下文'))}
}

function composerProviders(){
  const defaultName=projectConfig.defaultAgent.trim().toLowerCase()
  const preferred=({codex:'codex','claude code':'claude',claude:'claude',agy:'antigravity',antigravity:'antigravity'})[defaultName]||'custom'
  const ids=Object.keys(providerNames).filter(id=>{
    const config=projectConfig.agents?.[id]
    return config?.enabled!==false&&(config||id===preferred)&&(id!=='custom'||config?.path)
  })
  return {ids,preferred}
}

function mainAgentFields(){
  const session=active.mainAgent
  const reply=turns.get(active.id)?.reply
  const options=[`<option value="">${tr('未绑定')}</option>`,...Object.entries(providerNames).map(([id,name])=>
    `<option value="${id}" ${session?.provider===id?'selected':''}>${name}</option>`)]
  return `<section class="box col" id="mainAgentFields">
    <div class="between"><h3>${tr('总 Agent')}</h3><div class="row">
      ${reply?.session?`<button type="button" class="link" id="useReply">${tr('使用最近回复会话')}</button>`:''}
      ${session?`<button type="button" id="openMain" class="link">${tr('打开原会话 ↗')}</button><button type="button" id="unbindMain" class="danger">${tr('解绑')}</button>`:''}
    </div></div>
    <select name="mainProvider" aria-label="${tr('总 Agent')}">${options.join('')}</select>
    <div class="col" id="mainDetails">
      <div class="agent-options">${field(tr('会话 ID'),groupInput('mainId',session?.sessionId))}
      ${field(tr('来源'),`<select name="mainSource"><option value="cli">${tr('终端 · CLI 续接')}</option><option value="desktop">${tr('桌面端 · 原会话投递')}</option></select>`)}</div>
      ${field(tr('原工作目录'),groupInput('mainCwd',session?.cwd,tr('绝对路径')))}
      ${sessionPicker()}
    </div>
  </section>`
}

function wireMainAgentFields(){
  const form=modal.querySelector('form').elements
  const update=()=>$('mainDetails').hidden=!form.mainProvider.value
  const fill=session=>{
    form.mainProvider.value=session?.provider||''
    form.mainSource.value=session?.source||'cli'
    form.mainId.value=session?.sessionId||''
    form.mainCwd.value=session?.cwd||''
    update()
  }
  form.mainProvider.onchange=update
  fill(active.mainAgent)
  if($('unbindMain'))$('unbindMain').onclick=()=>fill(null)
  if($('openMain'))$('openMain').onclick=()=>openComposerSession({session:active.mainAgent})
  if($('useReply'))$('useReply').onclick=()=>fill(turns.get(active.id).reply.session)
}

function readMainAgent(form){
  const provider=form.get('mainProvider')
  if(!provider)return null
  const source=form.get('mainSource'),sessionId=form.get('mainId').trim(),cwd=form.get('mainCwd').trim()
  if(!sessionId||!cwd)return fail(tr('请填写总 Agent 会话 ID 和原工作目录'))
  const existing=active.mainAgent
  if(existing?.provider===provider&&existing.sessionId===sessionId&&existing.source===source&&existing.cwd===cwd)return existing
  return {provider,sessionId,source,cwd}
}

async function openComposerSession(reply){
  const {session,text,resumeCommand}=reply
  let reason=''
  if(session){
    try{
      await services.openAgentSession({session})
      return
    }catch(error){
      reason=error.message||String(error)
    }
  }
  const details=[reason,session?.sessionId,session?.cwd,resumeCommand].filter(Boolean).join('\n')
  if(modal.open)return fail(details)
  dialog(tr('Agent 返回内容'),`<div class="reply-body">${escapeHTML(text)}</div>
    ${details?`<p class="note reply-body">${escapeHTML(details)}</p>`:''}
    ${session?'<div><button class="btn" id="copySession" type="button"></button></div>':''}`)
  if(!session)return
  const copyButton=$('copySession')
  copyButton.textContent=resumeCommand?tr('复制续接命令'):tr('复制会话 ID')
  copyButton.onclick=async()=>{
    try{
      await navigator.clipboard.writeText(resumeCommand||session.sessionId)
      copyButton.textContent=tr('已复制')
    }catch{fail(tr('请直接选中上方文本复制'))}
  }
}

const defaultAssistance={reviewer:'main',scope:'stage',autoResume:true,remember:false,allowNetwork:false,allowDeviceTests:false,backgroundNetwork:[],foregroundNetwork:[]}
const networkPurposes=localizedLabels({local:'本机通信',dependencies:'依赖下载',external:'外网访问',upload:'上传发布'})
const assistanceScopes=localizedLabels({background:'仅后台重试',action:'单项操作',stage:'当前阶段',task:'允许接管开发任务'})
function effectiveAssistance(flow){
  let current=flow
  let settings=flow?.assistance
  for(let depth=0;depth<10&&current?.parent&&!current.mainAgent;depth++){
    current=data.flows.find(item=>item.id===current.parent.workflow)
    if(!settings)settings=current?.assistance
  }
  return {...defaultAssistance,...settings}
}
function verifierFields(session){
  const options=Object.entries(providerNames).filter(([id])=>id!=='custom')
    .map(([id,name])=>`<option value="${id}" ${id===session?.provider?'selected':''}>${name}</option>`).join('')
  return `<section class="verify-session col">
    <div class="two">${field(tr('验收 Agent'),`<select name="assist-provider">${options}</select>`)}
      ${field(tr('独立会话 ID'),groupInput('assist-id',session?.sessionId))}</div>
    ${field(tr('会话工作目录'),groupInput('assist-cwd',session?.cwd,tr('原会话的绝对路径')))}
    ${sessionPicker()}
  </section>`
}
function readVerifier(form){
  const sessionId=form.get('assist-id')?.trim(),cwd=form.get('assist-cwd')?.trim()
  if(!sessionId||!cwd)return fail(tr('请填写独立验收会话 ID 和工作目录'))
  return {provider:form.get('assist-provider'),sessionId,cwd,source:'desktop'}
}
function assistanceFields(saved,inherited=false){
  const policy={...defaultAssistance,...saved}
  const select=(key,options)=>`<select name="assist-${key}">${Object.entries(options).map(([value,label])=>
    `<option value="${value}" ${policy[key]===value?'selected':''}>${label}</option>`).join('')}</select>`
  const toggle=(key,label)=>`<label class="check"><input type="checkbox" name="assist-${key}" ${policy[key]?'checked':''}>${label}</label>`
  return `<section class="box col" id="assist-settings">
    <h3>${tr('权限受阻时')}</h3>
    ${inherited?`<small>${tr('当前继承上级策略，修改后仅对本工作流生效。')}</small>`:''}
    <div class="two">
      ${field(tr('审批人'),select('reviewer',{main:tr('总 Agent'),user:tr('我来审批'),off:tr('关闭协助')}))}
      ${field(tr('协助范围'),select('scope',assistanceScopes))}
    </div>
    <div class="col" id="assist-options">
      ${toggle('autoResume',tr('前台完成或遇到可恢复的失败后自动续作'))}
      ${toggle('remember',tr('本次领取期间记住相同命令、目录和能力的前台批准'))}
      <details id="assist-network-options" open>
        <summary>${tr('联网审批')}</summary>
        <div class="col">
          <strong>${tr('优先交回后台')}</strong>
          <small>${tr('勾选后，总 Agent 可按用途批准下一次隔离 Codex 进程完整联网。授权覆盖整个进程，包括外网访问。')}</small>
          <div class="row">${['local','dependencies'].map(key=>
            `<label class="check"><input type="checkbox" name="assist-background-purpose" value="${key}" ${policy.backgroundNetwork.includes(key)?'checked':''}>${networkPurposes[key]}</label>`).join('')}
            ${toggle('allowNetwork',tr('外网访问及未分类申请'))}</div>
          <small>${tr('允许总 Agent 审批以下前台用途。实际访问由宿主控制，上传发布需逐次确认。')}</small>
          <div class="row">${['local','dependencies','external'].map(key=>
            `<label class="check"><input type="checkbox" name="assist-purpose" value="${key}" ${policy.foregroundNetwork.includes(key)?'checked':''}>${networkPurposes[key]}</label>`).join('')}</div>
          ${toggle('allowDeviceTests',tr('允许总 Agent 审批设备测试所需的本机通信'))}
          <small>${tr('仅限前台设备测试。其他本机通信与后台联网可分别授权。')}</small>
        </div>
      </details>
      <label class="check"><input type="checkbox" name="assist-verifier" ${policy.verificationSession?'checked':''}>${tr('指定独立验收协助会话')}</label>
      ${verifierFields(policy.verificationSession)}
      <p class="note">${tr('由本工作流或上级绑定的桌面总会话处理。前台执行遵循宿主审批，节点禁网设置优先。')}</p>
    </div>
    <div class="col" id="assist-grants" hidden></div>
  </section>`
}
async function showWorkflowGrants(workflow){
  const panel=$('assist-grants')
  if(!panel||!services.assistanceGrants)return
  const group=data.groupId
  try{
    const grants=await services.assistanceGrants({group,workflow})
    if(!panel.isConnected||group!==data.groupId)return
    panel.hidden=!grants.length
    panel.innerHTML=`<strong>${tr('已记住的工作流授权')}</strong>`+grants.map(grant=>
      `<div class="col box">
        <div class="between"><strong>${escapeHTML([targetName(grant.platform),grant.operation,networkPurposes[grant.networkScope]].filter(Boolean).join(' · '))}</strong>
        <button class="link danger" type="button" data-revoke="${escapeHTML(grant.requestId)}">${tr('撤销授权')}</button></div>
        <small>${escapeHTML(grant.directory)}</small><code>${escapeHTML(JSON.stringify(grant.command))}</code>
        <small>${escapeHTML(grant.capabilities.join(' · '))} · ${escapeHTML(grant.note)}</small>
      </div>`).join('')
    for(const button of panel.querySelectorAll('button[data-revoke]')){
      button.onclick=async()=>{
        button.disabled=true
        try{
          await services.revokeAssistanceGrant({group,workflow,requestId:button.dataset.revoke})
          if(!panel.isConnected)return
          await showWorkflowGrants(workflow)
          toast(tr('工作流授权已撤销'))
        }catch(error){button.disabled=false;fail(error.message||String(error))}
      }
    }
  }catch(error){if(panel.isConnected)fail(error.message||String(error))}
}
function wireAssistanceFields(){
  const fields=modal.querySelector('form').elements
  const update=()=>{
    const scope=fields['assist-scope'],reviewer=fields['assist-reviewer'].value
    scope.disabled=reviewer==='off'
    $('assist-options').hidden=scope.disabled
    fields['assist-autoResume'].disabled=scope.value==='background'
    fields['assist-remember'].disabled=!['stage','action'].includes(scope.value)
    fields['assist-allowNetwork'].disabled=reviewer!=='main'
    fields['assist-allowDeviceTests'].disabled=reviewer!=='main'||scope.value==='background'
    $('assist-network-options').hidden=reviewer!=='main'
    for(const purpose of modal.querySelectorAll('[name="assist-purpose"]'))purpose.disabled=scope.value==='background'
    fields['assist-verifier'].disabled=scope.disabled||scope.value==='background'
    $('assist-settings').querySelector('.verify-session').hidden=!fields['assist-verifier'].checked||fields['assist-verifier'].disabled
  }
  $('assist-settings').onchange=update
  update()
}
function readAssistance(form,prior=defaultAssistance){
  const reviewer=form.get('assist-reviewer')
  if(reviewer==='off')return {...prior,reviewer}
  const scope=form.get('assist-scope')
  const policy={...prior,reviewer,scope}
  if(reviewer==='main'){
    policy.allowNetwork=form.has('assist-allowNetwork')
    policy.backgroundNetwork=form.getAll('assist-background-purpose')
  }
  if(scope==='background')return policy
  if(reviewer==='main'){
    policy.foregroundNetwork=form.getAll('assist-purpose')
    policy.allowDeviceTests=form.has('assist-allowDeviceTests')
  }
  policy.autoResume=form.has('assist-autoResume')
  if(scope!=='task')policy.remember=form.has('assist-remember')
  if(form.has('assist-verifier')){
    policy.verificationSession=readVerifier(form)
    if(!policy.verificationSession)return
  }else delete policy.verificationSession
  return policy
}
