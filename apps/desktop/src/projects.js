'use strict'

const groupIcons=['Box','Layers','Workflow','Code2','Database','Heart','LayoutGrid']
const defaultProjectConfig={
  maxConcurrency:4,maxPerProvider:2,sourcePolicy:'smart',
  icon:'Box',description:'',defaultAgent:'Codex',checks:['编译检查','单元测试'],
  platforms:legacyPlatforms,roles:null,skills:[],conventions:'',worktreeDir:'',bindings:[],autoCleanWorktrees:true
}
let projectConfig=copy(defaultProjectConfig)

const swarmLimits=['maxConcurrency','maxPerProvider']
const sourcePolicies=localizedLabels({
  smart:'智能选择',
  'prefer-native':'优先原生子代理',
  'prefer-independent':'优先独立 Agent',
  'native-only':'仅原生子代理',
  'independent-only':'仅独立 Agent'
})
function sourcePolicyField(config,inherit=false){
  const selected=config.sourcePolicy??(inherit?'inherit':'smart')
  const choices=inherit?{inherit:tr('沿用项目组 · ')+sourcePolicies[projectConfig.sourcePolicy??'smart'],...sourcePolicies}:sourcePolicies
  return field(tr('Swarm 开发代理来源'),`<select name="sourcePolicy">${Object.entries(choices).map(([value,label])=>
    `<option value="${value}" ${selected===value?'selected':''}>${label}</option>`).join('')}</select>`)
}
function effectiveSourcePolicy(flow){
  return flow.sourcePolicy??projectConfig.sourcePolicy??'smart'
}
function concurrencyFields(config,inherit=false){
  const inputs=swarmLimits.map((key,index)=>{
    const placeholder=inherit?tr('项目组默认 ')+projectConfig[key]:''
    const value=config[key]??(inherit?'':defaultProjectConfig[key])
    return field(index?tr('同一提供商并发'):tr('总并发'),`<input type="number" name="${key}" min="1" max="255" placeholder="${placeholder}" value="${value}">`)
  })
  return `<div class="two">${inputs.join('')}</div>`
}

function projectRoles(config){
  if(config.roles)return [...config.roles]
  const bound=new Set(config.bindings.map(b=>b.platform).filter(p=>p!=='shared'))
  return config.platforms.map(p=>!bound.size||bound.has(p)?'开发':'跳过')
}

// Camera movement stays local to this device. It should not conflict with Agent writes.
function cameraKey(id=active.id){
  return 'devflow.camera.'+data.groupId+'.'+id
}
function rememberProjectView(){
  if(!storage.ready||!active||!data.groupId)return
  try{
    const fitted=isFitted()
    if(fitted&&platform===-1)localStorage.removeItem(cameraKey())
    else localStorage.setItem(cameraKey(),JSON.stringify({view:fitted?null:view,platform,target:active.platforms[platform]}))
  }catch{}
}
function restoreCamera(){
  if(!active||!data.groupId)return false
  try{
    const saved=JSON.parse(localStorage.getItem(cameraKey()))
    if(saved?.target)platform=active.platforms.indexOf(saved.target)
    else if(Number.isInteger(saved?.platform)&&saved.platform>=-1&&saved.platform<active.platforms.length)platform=saved.platform
    if(saved?.view&&Number.isFinite(saved.view.x)&&Number.isFinite(saved.view.y)&&saved.view.k>=.15&&saved.view.k<=2.2){
      view=saved.view
      fittedView=null
      return true
    }
  }catch{}
  return false
}
function restoreProjectView(){
  storage.restoredView=restoreCamera()
  if(!data.groupId)return
  try{
    const drafts=JSON.parse(sessionStorage.getItem('devflow.prompts.'+data.groupId)||'[]')
    for(const [key,value] of drafts)promptDrafts.set(key,value)
  }catch{}
}

function changeProject(change,activityTarget=null){
  locked(async()=>{
    const request={change,requestId:uid(),revision:storage.revision}
    const preview=await services.changeProject({...request,preview:true})
    const commit=async()=>{
      const result=await services.changeProject({...request,preview:false})
      storage.revision=result.revision
      if(activityTarget)sessionStorage.setItem('devflow.activity',JSON.stringify(activityTarget))
      try{
        sessionStorage.setItem('devflow.prompts.'+data.groupId,JSON.stringify([...promptDrafts]))
      }catch{}
      storage.ready=false
      location.reload()
    }
    if(preview.staleRuns.length){
      dialog(tr('确认项目组变更'),`<p>${preview.staleRuns.length} ${tr('项进行中的任务会因本次变更失效。执行记录和已有结果会保留。')}</p>
        <div class="box small">${preview.staleRuns.map(escapeHTML).join('<br>')}</div>`,
        tr('确认变更'),()=>locked(commit))
    }else await commit()
  })
}

let projectAnchor=null
function projectButton(sidebar){
  const label=sidebar
    ?`<span class="cube">${icon(projectConfig.icon,17)}</span><b class="ell grow">${escapeHTML(data.project)}</b>`
    :ell(data.project)
  return `<button type="button" data-do="project" class="${sidebar?'project':'crumb'}"
    aria-controls="projectPicker" aria-haspopup="dialog" aria-expanded="false"
    title="${escapeHTML(data.project)} ${tr('· 切换或管理项目组')}">${label}${icon('ChevronDown',14)}</button>`
}
function hideProjectGroups(returnFocus=false){
  if(projectPicker.hidden)return
  projectPicker.hidden=true
  projectPicker.replaceChildren()
  projectAnchor.setAttribute('aria-expanded','false')
  if(returnFocus)projectAnchor.focus({preventScroll:true})
  projectAnchor=null
}
function projectPickerKeydown(event){
  if(!['Escape','Enter','ArrowDown','ArrowUp'].includes(event.key))return
  const input=projectPicker.querySelector('input[type="search"]')
  const choices=Array.from(projectPicker.querySelectorAll('.group-list .group-choice'))
  if(event.key==='Escape'){
    event.preventDefault()
    hideProjectGroups(true)
  }else if(event.key==='Enter'&&event.target===input){
    event.preventDefault()
    if(choices[0]?.dataset.do==='switchGroup')choices[0].click()
  }else if(['ArrowDown','ArrowUp'].includes(event.key)&&!event.target.matches('[type="radio"]')){
    event.preventDefault()
    const row=event.target.closest('.group-line')?.querySelector('.group-choice')
    const items=[input,...choices]
    const index=items.indexOf(row||input)
    const step=event.key==='ArrowDown'?1:-1
    items[(index+step+items.length)%items.length].focus()
  }
}
function projectRow(group,groups,current,search){
  const {id,name,archivedAt,directories=[]}=group
  const row=document.createElement('div')
  row.className='group-line row'+(current?' current':'')
  const path=directories.find(dir=>dir.normalize().toLocaleLowerCase().includes(search))||directories[0]
  const parts=path?.split(/[\\/]/).filter(Boolean)
  const shortPath=parts?.length>2?'…/'+parts.slice(-2).join('/'):path
  const count=group.workflows+tr(' 条工作流')
  const details=archivedAt?new Date(archivedAt).toLocaleDateString(appLocale)+tr(' 归档'):shortPath
  const summary=directories.length>1&&!archivedAt?directories.length+tr(' 个目录'):count
  const tip=[name,count,...directories].join('\n')
  const label=`<span class="cube">${icon(group.icon,16)}</span>
    <span class="grow ell"><b>${escapeHTML(name)}</b>
    <small class="muted">${summary}${details?' · '+escapeHTML(details):''}</small></span>`
  if(archivedAt){
    row.title=tip
    row.innerHTML=label+`<button type="button" class="btn group-choice" aria-label="${tr('恢复「')}${escapeHTML(name)}${tr('」')}">${icon('RotateCcw',14)}${tr('恢复')}</button>`
    row.querySelector('button').onclick=()=>{
      hideProjectGroups(true)
      restoreProjectGroup(group,groups)
    }
  }else{
    row.innerHTML=button('switchGroup',label+(current?tag(tr('当前'),'on'):''),'grow group-choice',id,tip)+
      actionIcon('editGroup','Settings2',tr('配置「')+name+tr('」'),id)+
      `<button type="button" class="iconbtn archive-group" title="${tr('归档项目组')}" aria-label="${tr('归档项目组「')}${escapeHTML(name)}${tr('」')}">${icon('Archive',16)}</button>`
    row.querySelector('.group-choice').setAttribute('aria-current',String(current))
    row.querySelector('.archive-group').onclick=()=>dialog(tr('归档项目组'),
      `<p>${tr('归档「')}${escapeHTML(name)}${tr('」及其工作流？')}</p>
      <p class="note">${tr('工程绑定、知识库、方案及历史记录可随项目组一起恢复。归档后可以重新使用这个名称。')}</p>`,
      tr('归档'),()=>changeProject({action:'archive',id}))
  }
  return row
}

async function showProjectGroups(archived=false,trigger){
  if(trigger===projectAnchor)return hideProjectGroups(true)
  hideProjectGroups()
  hideCanvasMenu()
  clearTimeout(sidebarCloseTimer)
  projectAnchor=trigger||document.querySelector('#sidebar:not([inert]) .project')||
    $('top').querySelector(narrow()?'[data-do="sidebar"]':'.crumb')
  const rect=projectAnchor.getBoundingClientRect()
  projectAnchor.setAttribute('aria-expanded','true')
  projectPicker.innerHTML=`<div class="row group-search">
    <label class="grow">${icon('Search',15)}<input type="search" aria-label="${tr('搜索项目组或工作目录')}" autocomplete="off"></label>
    ${button('newGroup',icon('Plus',15)+tr('新建'),'link','',tr('新建项目组'))}</div>
    <div class="group-list"><div class="empty">${tr('正在读取项目组…')}</div></div>
    <div class="between group-footer">
      <button type="button" class="group-toggle"></button>
      <div class="row small muted">${tr('应用外观')}<div class="appearance" role="group" aria-label="${tr('应用外观')}">
      ${appearances.map(mode=>`<label><input type="radio" name="appearance" value="${mode}" ${mode===appAppearance?'checked':''}>${tr(mode)}</label>`).join('')}
      </div></div>
    </div>
    ${button('worktreeStorage',icon('Database',15)+tr('工作区空间'),'group-toggle')}
    <label class="between language-row small muted">${tr('语言')}${appLocale==='zh-CN'?' / Language':''}
      <select id="language" name="language">
        <option value="system">${tr('跟随系统')}</option>
        <option value="zh-CN">简体中文</option>
        <option value="en-US">English</option>
      </select>
    </label>`
  const language=projectPicker.querySelector('#language')
  language.value=appLanguage
  language.onchange=()=>setLanguage(language.value)
  const input=projectPicker.querySelector('[type="search"]')
  const list=projectPicker.querySelector('.group-list')
  const toggle=projectPicker.querySelector('.group-toggle')
  projectPicker.querySelector('.appearance').onchange=event=>{
    setAppearance(event.target.value)
    paintMap()
  }
  projectPicker.hidden=false
  projectPicker.style.left=Math.max(8,Math.min(rect.left,innerWidth-projectPicker.offsetWidth-8))+'px'
  projectPicker.style.top=rect.bottom+6+'px'
  projectPicker.style.maxHeight=innerHeight-rect.bottom-16+'px'
  function updateControls(){
    input.placeholder=archived?tr('搜索已归档项目组'):tr('搜索项目组或工作目录')
    toggle.innerHTML=archived?icon('Layers',15)+tr('使用中'):icon('Archive',15)+tr('已归档')
    input.focus()
  }
  toggle.disabled=true
  updateControls()
  try{
    const saved=await save()
    if(!list.isConnected)return
    if(!saved)return showSaveError()
    const result=await services.projectGroups()
    if(!list.isConnected)return
    if(result.revision!==storage.revision)return location.reload()
    function filter(){
      const search=input.value.trim().normalize().toLocaleLowerCase()
      list.replaceChildren()
      for(const group of result.groups){
        if(Boolean(group.archivedAt)!==archived)continue
        const fields=[group.name,...(group.directories||[])]
        if(!fields.some(text=>text.normalize().toLocaleLowerCase().includes(search)))continue
        list.append(projectRow(group,result.groups,group.id===result.currentId,search))
      }
      list.scrollTop=0
      if(!list.children.length)list.innerHTML=`<div class="empty">${search?tr('未找到项目组'):archived?tr('暂无已归档项目组'):tr('暂无使用中的项目组')}</div>`
    }
    input.oninput=filter
    toggle.disabled=false
    toggle.onclick=()=>{
      archived=!archived
      input.value=''
      updateControls()
      filter()
    }
    filter()
  }catch(error){
    if(!list.isConnected)return
    hideProjectGroups(true)
    toast(error.message||String(error))
  }
}

const worktreeReasons=localizedLabels({
  shared:'多个运行共用',active:'仍在使用或待验收',linked:'关键代码仍在引用',
  retained:'保留源码和本地文件',unavailable:'Git 或目录校验失败'
})
let worktreeJob=null

function worktreeSize(bytes){
  const units=['B','KiB','MiB','GiB','TiB']
  const scale=bytes?Math.min(units.length-1,Math.floor(Math.log2(bytes)/10)):0
  return (bytes/1024**scale).toLocaleString(appLocale,{maximumFractionDigits:2})+' '+units[scale]
}

async function showWorktreeStorage(tokens=[]){
  const title=tr('工作区空间')
  if(!worktreeJob){
    const running={applying:tokens.length>0}
    running.result=services.worktreeStorage(tokens).finally(()=>{worktreeJob=null})
    worktreeJob=running
  }
  const job=worktreeJob
  const progress=job.applying?tr('正在重新核对并清理所选工作区…'):tr('正在核对所有项目组的 Git 工作树。大型仓库可能需要几分钟。')
  dialog(title,`<div class="empty" role="status">${progress}</div>`)
  const panel=modal.querySelector('form')
  let report
  try{
    report=await job.result
  }catch(error){
    if(panel.isConnected&&modal.open)fail(error.message||String(error))
    else toast(error.message||String(error))
    return
  }
  if(!panel.isConnected||!modal.open){
    if(panel.isConnected&&job.applying)toast(tr('已清理 {0} 项',report.items.filter(item=>item.removed).length))
    return
  }
  if(job.applying){
    const removed=report.items.filter(item=>item.removed).length
    const skipped=report.items.filter(item=>!item.removed)
    const errors=skipped.filter(item=>item.error).map(item=>
      `<p class="note">${escapeHTML(item.name)} · ${escapeHTML(item.error)}</p>`).join('')
    dialog(title,`<div class="col">
      <h3>${tr('已清理 {0} 项',removed)} · ${worktreeSize(report.bytes)}</h3>
      ${skipped.length||report.unmatched?`<p class="note">${tr('部分工作区已变化或无法清理，请重新扫描。')}</p>`:''}
      ${errors}${button('worktreeStorage',tr('重新扫描'),'btn')}</div>`)
    return
  }
  const available=report.items.filter(item=>item.token).sort((a,b)=>b.bytes-a.bytes)
  const kept=report.items.filter(item=>!item.token)
  function row(item,index){
    const label=item.action==='cache'?tr('仅构建缓存'):item.archived?tr('已核对验收快照'):tr('干净工作树')
    const paths=(item.paths||[]).map(path=>path===item.root?'':escapeHTML(path.slice(item.root.length+1))).filter(Boolean)
    const caption=[item.project,runNames[item.status],tr('第 {0} 次领取',item.generation),item.token?label:worktreeReasons[item.reason]].join(' · ')
    return `<div class="row worktree-row">
      ${item.token?`<input type="checkbox" name="workspace" value="${index}" aria-label="${escapeHTML(item.name)}">`:''}
      <details class="grow"><summary>
        <span class="between"><b class="ell">${escapeHTML(item.name||item.run)}</b>${item.token?`<b>${worktreeSize(item.bytes)}</b>`:''}</span>
        <small class="muted">${escapeHTML(caption)}</small></summary>
        <div class="worktree-paths small muted">${escapeHTML(item.root)}
        ${paths.length?'<br>'+paths.join('<br>'):''}${item.error?'<br>'+escapeHTML(item.error):''}</div>
      </details></div>`
  }
  dialog(title,`<section class="worktree-summary">
      <div class="between"><b>${tr('所有项目组 · 预计可回收')}</b><strong class="accent">${worktreeSize(report.bytes)}</strong></div>
      <p class="note">${tr('仅列出有运行记录的工作区。展开可核对具体路径，清理后构建缓存需重新生成。')}</p>
    </section>
    ${available.length?`<div><div class="between"><label class="check"><input type="checkbox" id="approvedWorktrees">${tr('选择已验收项')}</label>
      <small class="muted" id="selectedStorage" aria-live="polite"></small></div>${available.map(row).join('')}</div>`:`<p class="note">${tr('当前没有可清理的工作区。')}</p>`}
    ${kept.length?`<details><summary>${tr('受保护或已跳过 · {0} 项',kept.length)}</summary>${kept.map(row).join('')}</details>`:''}`,
    available.length?tr('清理所选项'):'',form=>{
      const chosen=form.getAll('workspace').map(i=>available[i].token)
      if(chosen.length)showWorktreeStorage(chosen)
    },true)
  if(!available.length)return
  const approved=$('approvedWorktrees')
  const boxes=[...modal.querySelectorAll('[name=workspace]')]
  const accepted=boxes.filter(box=>available[box.value].status==='accepted')
  approved.disabled=!accepted.length
  function updateSelection(){
    const selected=boxes.filter(box=>box.checked)
    const size=selected.reduce((sum,box)=>sum+available[box.value].bytes,0)
    approved.checked=accepted.length>0&&accepted.every(box=>box.checked)
    approved.indeterminate=!approved.checked&&accepted.some(box=>box.checked)
    $('selectedStorage').textContent=tr('已选 {0} 项',selected.length)+' · '+worktreeSize(size)
    modal.querySelector('[type=submit]').disabled=!selected.length
  }
  approved.onchange=()=>{
    for(const box of accepted)box.checked=approved.checked
    updateSelection()
  }
  for(const box of boxes)box.onchange=updateSelection
  updateSelection()
}

function restoreProjectGroup(group,groups){
  const taken=new Set(groups.filter(g=>!g.archivedAt).map(g=>g.name.trim().normalize()))
  const restore=name=>changeProject({action:'restore',id:group.id,name})
  if(!taken.has(group.name.trim().normalize()))return restore(group.name)
  let name=group.name.slice(0,60)+tr(' · 恢复')
  for(let i=2;taken.has(name.normalize());i++)name=group.name.slice(0,60)+tr(' · 恢复 ')+i
  dialog(tr('重命名并恢复项目组'),`<p>${tr('已有项目组使用「')}${escapeHTML(group.name)}」。</p>
    ${field(tr('恢复后的名称'),textInput('name',name))}`,tr('恢复项目组'),form=>restore(form.get('name').trim()))
}

function groupInput(name,value='',hint=''){
  return `<input name="${name}" autocomplete="off" value="${escapeHTML(value)}" placeholder="${escapeHTML(hint)}">`
}
function groupText(name,value,hint=''){
  return `<textarea name="${name}" placeholder="${escapeHTML(hint)}">${escapeHTML(value)}</textarea>`
}
const projectLines=value=>value.split(/\r?\n/).map(s=>s.trim()).filter(Boolean)
const groupTool=(action,text,style='btn')=>`<button type="button" data-group-tool="${action}" class="${style}">${text}</button>`

async function editProjectGroup(id){
  let group
  if(id!==undefined){
    if(!await save())return showSaveError()
    id=id||data.groupId
    try{
      const result=await services.projectDetails({id})
      if(result.revision!==storage.revision)return location.reload()
      group=result.group
    }catch(error){return toast(error.message||String(error))}
  }
  const config=group?.config??copy(defaultProjectConfig)
  const checkNames=editableChecks(config.checks)
  const ids=[...config.platforms]
  const manualRoles=new Map(projectRoles(config).map((role,i)=>[ids[i],role]))
  const tabs=[tr('基本信息'),tr('开发平台'),tr('执行与验收'),tr('Agent 管理')]
  dialog(group?tr('项目组配置'):tr('新建项目组'),`<div class="project-form col">
    <div class="group-tabs row">${tabs.map((label,i)=>groupTool('tab'+i,label,i===0?'active':'')).join('')}</div>
    <section class="group-section stack">
      ${field(tr('项目组名称'),textInput('name',group?.name,tr('请输入项目组名称')))}
      <div class="col"><h3>${tr('项目图标')}</h3><div class="row group-icons">
       ${groupIcons.map(key=>`<label title="${key}"><input type="radio" name="icon" value="${key}" ${key===config.icon?'checked':''}>${icon(key,18)}</label>`).join('')}
      </div></div>
      ${field(tr('项目描述'),groupText('description',config.description,tr('工程用途与开发范围')))}
      <div class="between group-shortcut">${icon('GitBranch',18)}<span class="grow" id="bindingSummary"></span>
      ${groupTool('tab1',tr('配置开发平台 ')+icon('ChevronRight',14),'link')}</div>
    </section>
    <section class="group-section stack" hidden>
      <div class="col">
        <h3>${tr('新工作流的开发目标')}</h3>
        <div class="row target-list" id="groupTargets"></div>
        <div class="row group-path">
          <input name="targetId" aria-label="${tr('开发目标 ID')}" maxlength="64" list="targetOptions" autocomplete="off" placeholder="${tr('选择或输入目标 ID，如 web、api、rust')}">
          <datalist id="targetOptions"></datalist>
          ${groupTool('addTarget',icon('Plus',14)+tr('添加目标'))}
        </div>
        <span class="small muted">${tr('已有工作流可在工作流设置中追加目标。')}</span>
      </div>
      <div class="col">
        <h3>${tr('扫描工作目录')}</h3>
        <div class="row group-path">${groupInput('root','',tr('选择项目或多个仓库的上级目录'))}
          ${groupTool('pickRoot',tr('选择目录'))}${groupTool('scan',icon('Search',15)+tr('扫描'),'btn solid')}</div>
        <details class="project-rules">
          <summary>${tr('自定义扫描规则')}</summary>
          <p class="note">${tr('填写 JSON 数组。每条规则中的文件和目录须全部存在，路径相对于待识别的工程。多条规则可以使用同一个目标 ID。')}</p>
          ${groupText('scanRules',config.scanRules?.length?JSON.stringify(config.scanRules,null,2):'','[{"id":"unity","name":"Unity","detect":{"directories":["Assets","ProjectSettings"],"files":["Packages/manifest.json"]}}]')}
        </details>
        <div id="scanResults" aria-live="polite"></div>
      </div>
      <div class="col">
        <div class="between"><h3>${tr('工程与仓库')}</h3>${groupTool('add',icon('Plus',14)+tr('手动添加'),'link')}</div>
        <div id="bindings" class="col"></div>
      </div>
      <div class="col"><label class="check"><input type="checkbox" name="autoRoles" ${config.roles?'':'checked'}>${tr('根据绑定的工程设置新工作流的参与平台')}</label>
        <div id="groupRoles"></div>
      </div>
      ${field(tr('Git Worktree 目录'),groupInput('worktreeDir',config.worktreeDir,tr('默认使用 DevFlow 数据目录下的 Worktrees')))}
      ${field(tr('失败工作区保留天数'),`<input type="number" name="failedWorktreeRetentionDays" min="0" max="365" step="1" required value="${config.failedWorktreeRetentionDays??7}">`)}
      <p class="note">${tr('从最后一次失败起算，填 0 关闭定时回收。全新重试入队后立即回收旧工作区。')}</p>
      <label class="check"><input type="checkbox" name="autoCleanWorktrees" ${config.autoCleanWorktrees!==false?'checked':''}>
        ${tr('自动清理已验收的工作区')}</label>
      <p class="note">${tr('验收后清理旧副本和子任务构建缓存。下游全部通过、工作流完成或父任务集成后回收对应工作树。保留本地改动，验收满 24 小时定期复查。')}</p>
    </section>
    <section class="group-section stack" hidden>
      ${field(tr('默认 Agent'),groupInput('defaultAgent',config.defaultAgent,tr('例如，Codex')))}
      ${sourcePolicyField(config)}
      ${concurrencyFields(config)}
      <div class="two">${field(tr('默认验收规则'),groupText('checks',[...checkNames.keys()].join('\n'),tr('每行一项')))}
      ${field(tr('项目 Skill'),groupText('skills',config.skills.join('\n'),tr('每行一个名称或路径')))}</div>
      ${field(tr('开发规范'),groupText('conventions',config.conventions,tr('代码约定、测试要求和交付规范')))}
      <p class="note">${tr('新节点继承默认 Agent 和验收规则。节点 Skill 留空时沿用项目 Skill。Agent 按「开发平台」中的工程配置执行构建和测试。')}</p>
    </section>
    <section class="group-section stack" hidden>
      <div class="between"><h3>${tr('本机执行能力')}</h3>${groupTool('detect',tr('检测本机'),'btn')}</div>
      <p class="note">${tr('使用本机 CLI 的模型、登录和代理配置。检测会读取命令帮助，实际权限取决于运行时的账号和环境。')}</p>
      ${agentSettings(config,group?.id)}
      <p class="note">${tr('自定义 Agent 通过标准输入接收任务。选择 JSONL 时，最后一行须为带 report 的 result 事件。')}</p>
    </section>
    </div>`,group?tr('保存配置'):tr('创建项目组'),submit,true)
  const form=modal.querySelector('form')
  const fields=form.elements
  const sections=[...form.querySelectorAll('.group-section')]
  const bindingList=form.querySelector('#bindings')
  const scanResults=form.querySelector('#scanResults')
  const live=()=>form.isConnected&&modal.open
  let candidates=[]
  function tab(index){
    sections.forEach((section,i)=>{section.hidden=i!==index})
    form.querySelectorAll('.group-tabs button').forEach((el,i)=>el.classList.toggle('active',i===index))
    form.querySelector('.scroll').scrollTop=0
  }
  function bindingOptions(selected){
    return [...ids,'shared'].map(id=>`<option value="${id}" ${id===selected?'selected':''}>${targetName(id)}</option>`).join('')
  }
  function refreshTargets(){
    $('groupTargets').innerHTML=ids.map(id=>
      `<button type="button" class="row" data-group-tool="removeTarget" data-target="${id}" title="${tr('移除')} ${id}" aria-label="${tr('移除')} ${targetName(id)}">${targetName(id)}${icon('X',13)}</button>`
    ).join('')
    $('targetOptions').innerHTML=[...platformLabels.keys()].filter(id=>id!=='shared'&&!ids.includes(id))
      .map(id=>`<option value="${id}">${targetName(id)}</option>`).join('')
    for(const select of bindingList.querySelectorAll('[name="platform"]')){
      select.innerHTML=bindingOptions(select.value)
    }
    $('groupRoles').innerHTML=roleFields(ids.map(id=>manualRoles.get(id)??'开发'),ids)
    syncRoles()
  }
  function addTarget(id){
    if(!validPlatform(id))return fail(tr('目标 ID 以小写字母开头，支持小写字母、数字、短横线和下划线。shared 用于公共工程。'))
    if(ids.includes(id))return fail(tr('该开发目标已存在'))
    ids.push(id)
    refreshTargets()
    fields.targetId.value=''
  }
  function removeTarget(id){
    if(ids.length===1)return fail(tr('请至少保留一个开发目标'))
    if([...bindingList.querySelectorAll('select')].some(el=>el.value===id))return fail(tr('请先更改或移除该目标的工程绑定'))
    ids.splice(ids.indexOf(id),1)
    refreshTargets()
  }
  fields.targetId.onkeydown=event=>{
    if(event.key==='Enter'&&!event.isComposing){
      event.preventDefault()
      form.querySelector('[data-group-tool="addTarget"]').click()
    }
  }
  function syncRoles(){
    const platforms=[...bindingList.querySelectorAll('[name="platform"]')].map(el=>({platform:el.value}))
    const labels=projectRoles({platforms:ids,bindings:platforms})
    const auto=fields.autoRoles.checked
    form.querySelectorAll('#groupRoles select').forEach((el,i)=>{
      el.disabled=auto
      el.value=roleOptions.indexOf(auto?labels[i]:manualRoles.get(ids[i])??'开发')
    })
    form.querySelector('#bindingSummary').textContent=platforms.length?tr('已添加 ')+platforms.length+tr(' 个工程'):ids.length+tr(' 个开发目标 · 可扫描工程目录')
  }

  function appendBinding(binding={},expanded=false){
    const item=document.createElement('details')
    item.className='binding'
    item.open=expanded
    const options=bindingOptions(binding.platform)
    item.innerHTML=`<summary><span class="row">${icon('ChevronRight',14)}<b></b><span class="ell grow"></span>${icon('GitBranch',14)}<small></small></span></summary>
      <div class="col binding-body">
        <div class="two">${field(tr('平台'),`<select name="platform">${options}</select>`)}${field(tr('优先 Agent'),groupInput('agent',binding.agent,tr('沿用项目默认值')))}</div>
        <div class="row group-path">${groupInput('directory',binding.directory,tr('工程目录'))}${groupTool('pick',tr('选择工程目录'))}</div>
        <div class="small muted git-info"></div>
        <div class="two">${field(tr('基准分支'),groupInput('baseBranch',binding.baseBranch))}${field(tr('目标分支'),groupInput('targetBranch',binding.targetBranch))}</div>
        ${field(tr('编译命令'),groupInput('buildCommand',binding.buildCommand))}
        ${field(tr('测试命令'),groupInput('testCommand',binding.testCommand))}
        <details class="project-rules">
          <summary>${tr('环境准备与依赖缓存')}</summary>
          ${field(tr('交给 Agent 的准备说明'),groupText('preparation',binding.preparation||'',tr('例如，按锁文件恢复依赖，生成预览产物')))}
          <div class="two">
            ${field(tr('必需工具'),groupInput('requiredTools',(binding.requiredTools||[]).join(', '),tr('可执行文件名，逗号分隔')))}
            ${field(tr('最低可用空间（MiB）'),groupInput('minFreeMb',binding.minFreeMb??'',tr('Git 隔离默认 2048，其他默认 1')))}
          </div>
          ${field(tr('依赖路径'),groupText('dependencyPaths',(binding.dependencyPaths||[]).join('\n'),tr('相对工程目录，每行一个。缺少时交由 Agent 恢复')))}
          <div class="two">
            ${field(tr('锁文件'),groupInput('lockFile',binding.lockFile,tr('相对仓库根目录')))}
            ${field(tr('工具链版本'),groupInput('toolchain',binding.toolchain,tr('例如 Node 22 / pnpm 11')))}
          </div>
          <small class="muted">${tr('指定锁文件后，隔离 CLI 任务可复用包管理器缓存。工具链或锁文件变化时使用新缓存。')}</small>
        </details>
        <div>${groupTool('remove',icon('Trash2',14)+tr('移除绑定'),'danger')}</div>
      </div>`
    const control=name=>item.querySelector('[name="'+name+'"]')
    function refresh(){
      const path=control('directory').value.trim()
      const original=path===binding.directory
      item.querySelector('summary b').textContent=targetName(control('platform').value)
      item.querySelector('summary .ell').textContent=path||tr('待选择目录')
      item.querySelector('summary small').textContent=original&&binding.branch||'—'
      const info=item.querySelector('.git-info')
      if(!original)info.textContent=tr('保存时识别 Git 仓库与工程子目录')
      else if(!binding.repository)info.textContent=tr('未找到 Git 仓库')
      else info.textContent=tr('仓库 · ')+binding.repository+tr('　子目录 · ')+(binding.subdirectory||tr('根目录'))+tr('　扫描时分支 · ')+(binding.branch||tr('未识别'))
    }
    item.oninput=refresh
    bindingList.append(item)
    refresh()
    syncRoles()
    if(expanded)item.scrollIntoView({block:'nearest'})
  }
  refreshTargets()
  for(const binding of config.bindings)appendBinding(binding)
  syncRoles()
  form.onchange=event=>{
    if(event.target.closest('#groupRoles')){
      const i=Number(event.target.name.slice(4))
      manualRoles.set(ids[i],roleOptions[Number(event.target.value)])
    }
    if(event.target.name==='platform'||event.target.name==='autoRoles')syncRoles()
  }
  function bound(binding){
    return [...bindingList.children].some(item=>item.querySelector('[name="platform"]').value===binding.platform&&
      item.querySelector('[name="directory"]').value.trim()===binding.directory)
  }
  function readScanRules(){
    const raw=fields.scanRules.value.trim()
    if(!raw)return []
    let rules
    try{rules=JSON.parse(raw)}catch{throw new Error(tr('扫描规则 JSON 格式错误'))}
    if(!Array.isArray(rules))throw new Error(tr('扫描规则需填写 JSON 数组'))
    return rules
  }
  async function scan(button){
    const root=fields.root.value.trim()
    if(!root)return fail(tr('请先选择要扫描的工作目录'))
    const raw=fields.scanRules.value
    const rules=readScanRules()
    button.disabled=true
    scanResults.textContent=tr('正在识别工程与仓库…')
    try{
      const result=await services.scanProjects({root,rules})
      if(!live()||root!==fields.root.value.trim()||raw!==fields.scanRules.value)return
      const matches=result.candidates.filter(item=>!bound(item.binding))
      candidates=matches.map(item=>item.binding)
      const rows=candidates.map((binding,i)=>{
        const unique=!result.incomplete&&candidates.filter(b=>b.platform===binding.platform).length===1
        const exists=[...bindingList.querySelectorAll('select')].some(el=>el.value===binding.platform)
        return `<label class="row candidate"><input type="checkbox" value="${i}" ${unique&&!exists?'checked':''}>
          <span class="grow col"><b>${targetName(binding.platform)} · ${escapeHTML(binding.branch||tr('未识别分支'))}</b>
          <span class="small">${escapeHTML(binding.directory)}</span>
          <span class="small muted">${escapeHTML(statusText(matches[i].evidence))}</span>
          <span class="small muted">${escapeHTML(binding.repository?tr('仓库 · ')+binding.repository:tr('未找到 Git 仓库'))}</span></span></label>`
      })
      scanResults.innerHTML=`<div class="scan-report col"><div class="between"><b>${result.repositories.length} ${tr('个仓库 ·')} ${rows.length} ${tr('个可添加工程')}</b>
       ${rows.length?groupTool('accept',tr('添加所选工程'),'btn'):''}</div>${rows.join('')}
       ${!rows.length?result.repositories.map(r=>`<span class="small muted">${escapeHTML(r.root)} · ${escapeHTML(r.branch||tr('未识别分支'))}</span>`).join(''):''}
       ${result.warnings.slice(0,5).map(w=>`<span class="orange small">${escapeHTML(statusText(w))}</span>`).join('')}</div>`
    }catch(error){
      scanResults.replaceChildren()
      throw error
    }finally{button.disabled=false}
  }
  fields.root.oninput=fields.scanRules.oninput=()=>scanResults.replaceChildren()
  fields.root.onkeydown=event=>{
    if(event.key!=='Enter'||event.isComposing)return
    event.preventDefault()
    form.querySelector('[data-group-tool="scan"]').click()
  }
  form.onclick=async event=>{
    const tool=event.target.closest('[data-group-tool]')
    if(!tool)return
    $('error').textContent=''
    const action=tool.dataset.groupTool
    const item=tool.closest('details')
    try{
      if(action==='detect')return await checkAgents(form)
      if(action.startsWith('tab')){
        tab(Number(action.slice(3)))
        if(action==='tab3'&&!form.querySelector('#codexDetection').textContent)await checkAgents(form)
        return
      }
      if(action==='scan')return await scan(tool)
      if(action==='pick'||action==='pickRoot'){
        const path=await services.chooseDirectory()
        if(!live()||!path)return
        const field=item?item.querySelector('[name="directory"]'):fields.root
        field.value=path
        field.dispatchEvent(new Event('input',{bubbles:true}))
      }
      if(action==='addTarget')return addTarget(fields.targetId.value.trim())
      if(action==='removeTarget')return removeTarget(tool.dataset.target)
      if(action==='add')appendBinding({},true)
      if(action==='remove'){item.remove();syncRoles()}
      if(action==='accept'){
        const selected=[...scanResults.querySelectorAll('input:checked')]
        if(!selected.length)return fail(tr('请选择需要添加的工程'))
        for(const el of selected){
          const binding=candidates[+el.value]
          if(binding.platform!=='shared'&&!ids.includes(binding.platform))addTarget(binding.platform)
          if(!bound(binding))appendBinding(binding)
        }
        scanResults.replaceChildren()
      }
    }catch(error){if(live())fail(error.message||String(error))}
  }
  function submit(values){
    $('error').textContent=''
    const name=values.get('name').trim()
    if(!name){tab(0);return fail(tr('请填写项目组名称'))}
    const bindings=[...bindingList.children].map(item=>{
      const binding=Object.fromEntries([...item.querySelectorAll('input,select,textarea')].map(el=>[el.name,el.value.trim()]))
      binding.requiredTools=binding.requiredTools.split(/[,，\s]+/).filter(Boolean)
      binding.dependencyPaths=projectLines(binding.dependencyPaths)
      if(binding.minFreeMb)binding.minFreeMb=Number(binding.minFreeMb)
      else delete binding.minFreeMb
      return binding
    })
    if(bindings.some(b=>b.minFreeMb!=null&&(!Number.isInteger(b.minFreeMb)||b.minFreeMb<1||b.minFreeMb>4294967295))){
      tab(1)
      return fail(tr('最低可用空间请填写正整数'))
    }
    if(bindings.some(b=>!b.directory)){tab(1);return fail(tr('请填写工程目录或移除空白绑定'))}
    if(!fields.failedWorktreeRetentionDays.validity.valid){
      tab(1)
      return fail(tr('失败工作区保留天数应为 0 到 365 的整数'))
    }
    const checks=projectLines(values.get('checks')).map(name=>checkNames.get(name)??name)
    const defaultAgent=values.get('defaultAgent').trim()
    if(!checks.length||!defaultAgent){tab(2);return fail(tr('请填写默认 Agent 和验收规则'))}
    if(swarmLimits.some(key=>!fields[key].value||!fields[key].validity.valid)){
      tab(2)
      return fail(tr('请填写 1 至 255 之间的整数作为并发额度'))
    }
    const roles=fields.autoRoles.checked?null:rolesFrom(values,ids)
    if(roles&&!roles.includes('开发')){tab(1);return fail(tr('请至少选择一个开发平台'))}
    let scanRules
    try{scanRules=readScanRules()}catch(error){tab(1);return fail(error.message)}
    let agents
    try{agents=readAgentSettings(values)}catch(error){tab(3);return fail(error.message)}
    const config={agents,scanRules,icon:values.get('icon'),description:values.get('description').trim(),defaultAgent,
      sourcePolicy:values.get('sourcePolicy'),
      maxConcurrency:+values.get('maxConcurrency'),maxPerProvider:+values.get('maxPerProvider'),
      checks,platforms:ids,roles,skills:projectLines(values.get('skills')),conventions:values.get('conventions').trim(),
      failedWorktreeRetentionDays:Number(values.get('failedWorktreeRetentionDays')),
      worktreeDir:values.get('worktreeDir').trim(),autoCleanWorktrees:values.has('autoCleanWorktrees'),bindings}
    changeProject(group?{action:'update',id,name,config}:{action:'create',name,config,activate:true})
  }
  form.noValidate=true
  fields.namedItem('name').removeAttribute('required')
}
