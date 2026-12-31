
'use strict'
const $ = id => document.getElementById(id)
const app = $('app'), board = $('board'), modal = $('modal')
const legacyPlatforms=['android','ios','ohos']
const platformLabels=new Map(Object.entries({
  android:'Android',ios:'iOS',ohos:'鸿蒙',web:'Web',node:'Node.js',rust:'Rust',
  python:'Python',go:'Go',flutter:'Flutter',macos:'macOS',windows:'Windows',linux:'Linux',shared:'公共工程 / Flutter'
}))
const validPlatform=id=>typeof id==='string'&&id!=='shared'&&/^[a-z][a-z0-9_-]{0,63}$/.test(id)
const targetName=id=>platformLabels.has(id)?tr(platformLabels.get(id)):id
const platformIds=(flow=active)=>flow?.platforms??projectConfig.platforms
const platformName=i=>targetName(platformIds()[i])
const indices=items=>items.map((_,i)=>i)
const modes = localizedLabels(['手动', '半自动', '全自动'])
const agents = ['Codex','Antigravity','Claude Code','Gemini CLI']
const checkLabels=['编译检查','单元测试','截图对比','人工确认']
const iconLabels=localizedLabels(['分析','界面','分享','讨论','验收','架构','模块','数据','代码','收藏','布局','子流程'])
const palette = {
  FileSearch: '#397bf3', Image:'#de9024', Share2:'#625aea', MessageSquareText:'#b05acd',
  FlaskConical:'#0caa87', Layers:'#337de9', Box:'#5854e7', Database:'#b27837',
  Code2:'#278bb3', Heart:'#e56078', LayoutGrid:'#6b61e8', Workflow:'#625aea'
}
const projectPicker=$('projectPicker')
const narrow=()=>innerWidth<=970, compact=()=>innerWidth<=800
const uid=()=>crypto.randomUUID()
const copy=value=>JSON.parse(JSON.stringify(value))
const escapeHTML = value => String(value??'').replace(/[&<>"']/g, ch=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[ch]))
function icon(name, size=16) {
  return `<svg class="icon icon-${name.toLowerCase()}" width="${size}" height="${size}" viewBox="0 0 24 24" aria-hidden="true">${graphics[name]||graphics.Box}</svg>`
}
function button(action,label,classes='',id='',tip='') {
  return `<button type="button" data-do="${action}" data-id="${escapeHTML(id)}" class="${classes}" ${tip?`title="${escapeHTML(tip)}" aria-label="${escapeHTML(tip)}"`:''}>${label}</button>`
}
const actionIcon=(action,name,tip,id='',size=17)=>button(action,icon(name,size),'iconbtn',id,tip)
const badge=(node,size=18)=>`<span class="badge" style="--hue:${palette[node.icon]}">${icon(node.icon,size)}</span>`
const tag=(name,style='')=>`<span class="tag ${style}">${escapeHTML(name)}</span>`
const ell=text=>`<span class="ell">${escapeHTML(text)}</span>`
const letter=index=>String.fromCharCode(65+index%26)+(index>=26?Math.floor(index/26):'')
const stamp=()=>new Date().toLocaleString(appLocale,{month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',hour12:false})
const makePlan=(title,description,ids=platformIds())=>({id:uid(),title,description,targets:indices(ids),draft:false})
const task=(name,shape,solution,ids=platformIds())=>({
  id:uid(),name,icon:shape,x:0,y:0,plans:[makePlan(solution,`${tr('实现')}${name}${tr('，按验收规则检查结果。')}`,ids)],
  live:ids.map(()=>0),states:ids.map(()=>'ready'),agent:projectConfig.defaultAgent,inheritAgent:true,checks:[...projectConfig.checks],history:[]
})
function blankTask(ids=platformIds()){
  return {
    ...task('','LayoutGrid','',ids),states:ids.map(()=>'unconfigured'),
    unconfigured:true,solution:'',plans:[],live:ids.map(()=>null)
  }
}
function workflow(name,type,nodes=[],links=[]){
  return {id:uid(),name,type,nodes,edges:links.map(([a,b])=>[nodes[a].id,nodes[b].id]),
    platforms:[...projectConfig.platforms],roles:projectRoles(projectConfig),mode:1,history:[],snapshots:[],published:0}
}
function template(name,type,titles){
  const items=titles||(type?[tr('接口与协议'),tr('数据访问层'),tr('业务服务层'),tr('页面接入')]:[tr('入口设计'),tr('页面布局'),tr('交互与反馈'),tr('结果验收')])
  return {...workflow(name,type),...taskChain(type,items,projectConfig.platforms)}
}
function taskChain(type,titles,ids=platformIds()){
  const shapes=type?['Code2','Database','Layers','Box']:['FileSearch','LayoutGrid','MessageSquareText','FlaskConical']
  const nodes=titles.map((title,i)=>task(title,shapes[i%4],type?tr('模块实现'):tr('默认方案'),ids))
  return {nodes,edges:nodes.slice(1).map((node,i)=>[nodes[i].id,node.id])}
}
// Repeated snapshots and duplicated nodes can refer to the same local image.
// Keep just one copy on disk. Workflow JSON exports still embed their own images.
function storedProject(project,includeCategories=false){
  const images=[]
  const document={...project,images}
  const backup=includeCategories?{project:document,config:{workflowCategories:categories()}}:document
  return JSON.stringify(backup,(key,value)=>{
    if(key!=='screenshot'||typeof value!=='string'||!value)return value
    const index=images.indexOf(value)
    return index<0?images.push(value)-1:index
  })
}
const data={flows:[]}
const expandedPlans=new Set()
let active=null
let selected=null, platform=-1, tab=0, focused=-1, view={x:0,y:0,k:1}
let multi=new Set()
const isSelected=id=>selected===id||multi.has(id)
const selection=()=>active?.nodes.filter(n=>isSelected(n.id))??[]
let undoStack=[],redoStack=[],collapsed=new Set(),hiddenInfo=compact(),hiddenSide=false
let modalSubmit,toastTimer,tool='select',drag=null,space=false
const width=236,height=132,rowPitch=226,columnGap=43,rowGap=60
const getNode=id=>active?.nodes.find(n=>n.id===id)
const currentNode=()=>getNode(selected)
const nodeLabel=n=>n.name.trim()||tr('未命名节点 ')+(active.nodes.indexOf(n)+1)
function nodeRole(node,i){
  if(!node?.targetRoles)return active.roles[i]
  const id=platformIds()[i]
  return Object.hasOwn(node.targetRoles,id)?node.targetRoles[id]:'跳过'
}
const outsidePlatform=node=>platform>=0&&nodeRole(node,platform)==='跳过'
function targets(node){
  const nodes=(node||!active.nodes.length)?[node]:active.nodes
  return indices(active.roles).filter(i=>nodes.some(item=>nodeRole(item,i)==='开发'))
}
const scope=node=>targets(node).filter(i=>(platform<0||i===platform)&&participatesInFlow(active,i))
function visiblePlatforms(node){
  if(platform>=0&&!outsidePlatform(node))return [platform]
  return indices(active.roles).filter(i=>nodeRole(node,i)!=='跳过')
}
const platformLabel=ids=>ids.map(i=>platformName(i)).join(tr('、'))
const shownIndex=node=>node.live[platform<0||outsidePlatform(node)?(targets(node)[0]??0):platform]
const planIndex=node=>focused>=0&&node.plans[focused]?focused:shownIndex(node)
function visiblePlans(node){
  if(!node||node.unconfigured)return []
  const platforms=visiblePlatforms(node)
  return node.plans.flatMap((plan,index)=>{
    const applies=platforms.filter(t=>plan.targets.includes(t))
    if(!applies.length&&!(plan.unconfigured&&(platform<0||outsidePlatform(node)||!plan.targets.length)))return []
    const current=applies.filter(t=>node.live[t]===index)
    const live=current.length>0
    const label=planStatus(node,plan,live)
    const available=scope(node).filter(t=>applies.includes(t)&&!current.includes(t)&&!plan.pendingTargets?.includes(t))
    return [{plan,index,live,label,platforms:live?current:applies,available}]
  })
}
const snapshotOf=()=>{const {snapshots,mainAgent,...body}=active;return copy(body)}
function save(){
  if(!storage.ready)return Promise.resolve(false)
  if(storage.noGroup){saveStatus();return Promise.resolve(true)}
  data.selection=selected
  data.expandedPlans=[...expandedPlans]
  data.focused=focused
  data.focusedPlan=currentNode()?.plans[focused]?.id??null
  data.panels={hiddenInfo,hiddenSide,collapsedCategories:[...collapsed],expandedWorkflows:[...expandedWorkflows],tab,mapPreference}
  return persist(data)
}
function toast(msg){
  $('toast').textContent=msg
  $('toast').classList.add('show')
  clearTimeout(toastTimer)
  toastTimer=setTimeout(()=>$('toast').classList.remove('show'),2800)
}
let editingField=null
const selectionState=()=>({selected,focused,multi:[...multi]})
function checkpoint(previousSelection=selectionState()){
  clearPreview(false)
  editingField=null
  undoStack.push({body:snapshotOf(),...previousSelection})
  if(undoStack.length>50)undoStack.shift()
  redoStack=[]
}
function record(label,note='',node=null,agent=node?.agent||tr('本地'),source='desktop'){
  const event={label,note,source,time:stamp()+' · '+agent}
  active.history.unshift(event)
  if(node)node.history.unshift(event)
}
function goBack(from,to){
  if(!from.length)return
  clearPreview(false)
  editingField=null
  to.push({body:snapshotOf(),...selectionState()})
  const last=from.pop()
  const refit=!active.nodes.length||!last.body.nodes.length
  const target=active.platforms[platform]
  delete active.categoryId
  delete active.splitRule
  Object.assign(active,last.body,{published:active.published})
  platform=active.platforms.indexOf(target)
  multi=new Set(last.multi)
  selected=last.selected;focused=last.focused;tab=0
  if(!visiblePlans(currentNode()).some(p=>p.index===focused))focused=-1
  render(refit)
  revealNode(selected)
}
function levels(flow){
  const layer=new Map(), pending=new Set(flow.nodes.map(n=>n.id))
  while(pending.size){
    let progress=false
    for(const id of pending){
      const parents=flow.edges.filter(e=>e[1]===id).map(e=>e[0])
      if(parents.every(p=>layer.has(p))){
        layer.set(id,Math.max(0,...parents.map(p=>layer.get(p)+1)))
        pending.delete(id)
        progress=true
      }
    }
    if(!progress)return null
  }
  return layer
}
function layout(flow){
  const ranks=levels(flow)
  if(!ranks)return
  const rows=[]
  flow.nodes.forEach(node=>{
    const rank=ranks.get(node.id)
    ;(rows[rank]??=[]).push(node)
  })
  rows.forEach((row,r)=>row.forEach((node,i)=>{
    node.x=(i-(row.length-1)/2)*(width+columnGap)
    node.y=r*rowPitch
  }))
  flow.arranged=true
}
// Stored coordinates refer to the original single-card layout. Expand rows
// around the same anchors so switching platforms never rewrites a saved drag.
const frames=new Map()
function measureCards(){
  frames.clear()
  const ranks=levels(active)
  const rows=[]
  for(const el of $('nodes').children){
    const id=el.dataset.node,rank=ranks.get(id)
    const w=el.offsetWidth,h=el.offsetHeight
    const append=el.querySelector('.node-add')
    const tail=append?append.offsetTop+append.offsetHeight+el.clientTop-h:0
    const row=rows[rank]??={above:0,below:0,second:0}
    row.second=Math.max(row.second,Math.min(row.above,h/2))
    row.above=Math.max(row.above,h/2)
    row.below=Math.max(row.below,h/2+tail)
    frames.set(id,{el,w,h,tail,dx:(width-w)/2,dy:(height-h)/2})
  }
  const offsets=[0]
  for(let r=1;r<rows.length;r++){
    const spacing=rows[r-1].below+rows[r].above+rowGap
    offsets[r]=offsets[r-1]+Math.max(0,spacing-rowPitch)
  }
  for(const n of active.nodes){
    const frame=frames.get(n.id),rank=ranks.get(n.id)
    frame.dy+=offsets[rank]
    frame.above=rows[rank].above-frame.h/2
    frame.below=rows[rank].below-frame.h/2
    // Once the top reaches the preceding row, only the bottom edge can grow.
    const neighbor=frame.above?rows[rank].above:rows[rank].second
    frame.centerRoom=rank?Math.max(neighbor,rowPitch-rows[rank-1].below-rowGap):Infinity
    positionCard(n)
  }
}
function positionCard(n){
  const box=frames.get(n.id)
  box.x=n.x+box.dx
  box.y=n.y+box.dy
  box.el.style.left=box.x+'px'
  box.el.style.top=box.y+'px'
}
const canvasTop=()=>$('tools').offsetTop+$('tools').offsetHeight+16
// Use the final panel widths even while the grid is animating.
function availableCanvasWidth(){
  const nav=hiddenSide||narrow()?0:$('sidebar').offsetWidth
  const panel=hiddenInfo?0:$('inspector').offsetWidth
  return app.clientWidth-nav-panel
}
let fittedView
const isFitted=()=>fittedView?.x===view.x&&fittedView.y===view.y&&fittedView.k===view.k
function fit(){
  const items=Array.from((previewFrames||frames).values())
  if(!items.length){
    view={x:0,y:0,k:1}
    fittedView={...view}
    return applyView()
  }
  const left=Math.min(...items.map(i=>i.x)),right=Math.max(...items.map(i=>i.x+i.w))
  const top=Math.min(...items.map(i=>i.y)),bottom=Math.max(...items.map(i=>i.y+i.h))+37
  const inset=canvasTop()
  const availW=board.clientWidth-56,availH=board.clientHeight-inset-24
  view.k=Math.max(.18,Math.min(1.14,availW/(right-left),availH/(bottom-top)))
  view.x=(board.clientWidth-(right+left)*view.k)/2
  view.y=inset+(availH-(bottom+top)*view.k)/2
  fittedView={...view}
  applyView()
}
function applyView(){
  if(!previewFrames&&drag?.mode!=='box')rememberProjectView()
  hideWireInsert()
  $('plane').style.transform=`translate(${view.x}px,${view.y}px) scale(${view.k})`
  $('plane').style.setProperty('--grip',Math.min(42,Math.max(18,17/view.k))+'px')
  $('plane').classList.toggle('compact',view.k<.62)
  $('plane').classList.toggle('enlarge',view.k>1.34)
  $('workspace').style.backgroundPosition=`${view.x}px ${view.y}px`
  if($('scale'))$('scale').textContent=Math.round(view.k*100)+'%'
  paintMap()
}
function zoom(mult,x=board.clientWidth/2,y=board.clientHeight/2){
  const k=Math.min(2.2,Math.max(.15,view.k*mult))
  view.x=x-(x-view.x)*k/view.k
  view.y=y-(y-view.y)*k/view.k
  view.k=k
  applyView()
}
function canvasPoint(clientX,clientY){
  const box=board.getBoundingClientRect()
  return {x:(clientX-box.left-view.x)/view.k,y:(clientY-box.top-view.y)/view.k}
}
function revealNode(id){
  const frame=frames.get(id)
  if(!frame)return
  if(frame.el.classList.contains('expanded'))return revealPlan(id)
  const available=availableCanvasWidth()
  const left=frame.x*view.k+view.x,top=frame.y*view.k+view.y
  const rightLimit=available-16-frame.w*view.k
  const bottomLimit=board.clientHeight-10-(frame.h+(view.k>1.34?70:48))*view.k
  view.x+=Math.max(16,Math.min(left,rightLimit))-left
  view.y+=Math.max(canvasTop(),Math.min(top,bottomLimit))-top
  applyView()
}
// Prefer the drop point. If occupied, try the nearest free side of an existing card.
function openSpot(point,parent){
  const boxes=Array.from(frames.values())
  const choices=[point]
  for(const box of boxes){
    choices.push({x:box.x-width-32,y:point.y},{x:box.x+box.w+32,y:point.y})
    if(!parent)choices.push(
      {x:point.x,y:box.y-height-68},{x:point.x,y:box.y+box.h+68},
      {x:box.x+box.w+columnGap,y:box.y},{x:box.x-width-columnGap,y:box.y},
      {x:box.x,y:box.y-rowPitch},{x:box.x,y:box.y+box.h+94})
  }
  const distance=p=>Math.hypot(p.x-point.x,p.y-point.y)
  return choices.sort((a,b)=>distance(a)-distance(b)).find(p=>boxes.every(box=>
    p.x+width+12<=box.x||p.x>=box.x+box.w+12||
    p.y+height+54<=box.y||p.y>=box.y+box.h+54))
}
function addBlank(point=null,parentId='',beforeId='',previousSelection){
  checkpoint(previousSelection)
  const parent=frames.get(parentId)
  if(beforeId){
    const before=frames.get(beforeId)
    const top=parent.y+parent.h+72
    const shift=Math.max(0,top+height+72-before.y)
    if(shift){
      for(const n of [getNode(beforeId),...descendants(beforeId)]){
        n.y+=shift
        positionCard(n)
      }
    }
    point={x:(parent.x+parent.w/2+before.x+before.w/2)/2,y:top+height/2}
    active.edges=active.edges.filter(([a,b])=>a!==parentId||b!==beforeId)
  }
  const center=point||{x:(board.clientWidth/2-view.x)/view.k,y:(board.clientHeight/2-view.y)/view.k}
  const start=parent&&!point?{x:parent.x+(parent.w-width)/2,y:parent.y+parent.h+94}
    :{x:center.x-width/2,y:center.y-height/2}
  const spot=openSpot(start,parent)
  const n=blankTask()
  if(active.enhancement==='swarm'){
    n.acceptance={mode:active.mode===2?'auto':'agent',reviewer:projectConfig.defaultAgent,maxRepairs:2}
  }
  active.nodes.push(n)
  if(parent)active.edges.push([parentId,n.id])
  if(beforeId){
    active.edges.push([n.id,beforeId])
    record(tr('在连线中插入节点'),nodeLabel(getNode(parentId))+' → '+nodeLabel(n)+' → '+nodeLabel(getNode(beforeId)))
  }
  selected=n.id;focused=-1;tab=0;hiddenInfo=false;tool='select'
  render(false,spot)
  revealNode(n.id)
  $('draftForm').elements.name.focus({preventScroll:true})
}
let sidebarMarkup='',sidebarCloseTimer
function updatePanels(){
  const sideOpen=narrow()?app.classList.contains('reveal'):!hiddenSide
  const infoOpen=!!active&&!hiddenInfo
  function update(id,action,label,open){
    app.classList.toggle(id==='sidebar'?'hideSide':'hideInfo',!open)
    $(id).inert=!open
    const toggle=$('top').querySelector(`[data-do="${action}"]`)
    if(!toggle)return
    toggle.title=(open?tr('收起'):tr('展开'))+label
    toggle.setAttribute('aria-label',toggle.title)
    toggle.setAttribute('aria-controls',id)
    toggle.setAttribute('aria-expanded',String(open))
  }
  update('sidebar','sidebar',tr('工作流侧栏'),sideOpen)
  update('inspector','info',tr('详情面板'),infoOpen)
}
function closeFloatingSidebar(){
  app.classList.remove('reveal')
  if(narrow())updatePanels()
}
function setToolbar(content){
  const search=active?actionIcon('commands','Search',tr('搜索与命令 ')+shortcut('K'),'',18):''
  $('top').innerHTML=`<div class="row window-actions">
    ${actionIcon('sidebar','PanelLeft',tr('工作流侧栏'),'',19)}${search}</div>
    <span class="vr"></span>${content}
    ${active?'<span class="vr"></span>'+actionIcon('info','PanelRight',tr('详情面板'),'',19):''}`
  updatePanels()
}
function renderSidebar(path){
  const sidebar=$('sidebar')
  const archiveCount=data.flows.filter(flow=>!flow.parent&&flow.archivedAt).length
  const markup=`${projectButton(true)}
    ${button('create',`${icon('Plus',16)}${tr('新建工作流')} <kbd>${shortcut('N')}</kbd>`,'btn newflow')}
    <div class="list">${categoryList()}</div>
    <div class="sidebar-foot">
      ${button('archives',icon('Archive',17)+tr('已归档')+(archiveCount?'<span class="archive-count">'+archiveCount+'</span>':''),'nav')}
      ${button('memory',icon('BookOpen',17)+tr('项目知识库'),'nav')}
      ${button('editGroup',icon('Layers',17)+tr('项目组配置'),'nav',data.groupId)}
      ${active?.enhancement==='swarm'?button('swarmPanel',icon('Workflow',17)+tr('Swarm 协作'),'nav'):''}
      ${active?button('history',icon('History',17)+tr('运行记录'),'nav')+button('settings',icon('Settings2',17)+tr('工作流设置'),'nav'):''}
    </div>`
  // Keep the clicked row in place for the native double-click after a flow switch.
  if(markup!==sidebarMarkup){
    const scrollTop=sidebar.querySelector('.list')?.scrollTop||0
    sidebar.innerHTML=markup
    sidebarMarkup=markup
    sidebar.querySelector('.list').scrollTop=scrollTop
  }
  const visible=path.find(flow=>!expandedWorkflows.has(flow.id))??active
  for(const entry of sidebar.querySelectorAll('[data-do="openFlow"]')){
    entry.classList.toggle('active',entry.dataset.id===visible?.id)
    if(entry.dataset.id===active?.id)entry.setAttribute('aria-current','page')
    else entry.removeAttribute('aria-current')
  }
  return archiveCount
}
function shell(){
  app.classList.toggle('no-flow',!active)
  const header=projectButton(false)
  if(storage.noGroup){
    $('sidebar').innerHTML=projectButton(true)
    setToolbar(header)
    $('emptyProject').innerHTML=`${icon('Layers',32)}<h2>${tr('选择一个项目组开始')}</h2>
       <div class="row">${button('groupArchives',tr('已归档项目组'),'btn')}${button('newGroup',icon('Plus')+tr('新建项目组'),'btn solid')}</div>`
    return
  }
  const path=flowPath(active)
  const archiveCount=renderSidebar(path)
  if(!active){
    setToolbar(header+'<div class="grow"></div><div class="row saved" id="saved"></div>')
    $('emptyProject').innerHTML=`${icon(archiveCount?'Archive':'Workflow',32)}<h2>${archiveCount?tr('所有工作流均已归档'):tr('新建第一条工作流')}</h2>
      <div class="row">${archiveCount?button('archives',tr('查看归档'),'btn'):''}${button('create',icon('Plus')+tr('新建工作流'),'btn solid')}</div>
      ${button('import',icon('Upload',14)+tr('导入工作流 JSON'),'link')}`
    return
  }
  $('emptyProject').replaceChildren()
  setToolbar(`${header}${icon('ChevronRight',14).replace('icon ','icon quiet crumb-arrow ')}
    ${subflowTrail(path)}
    <button class="title" data-do="flowOptions" title="${escapeHTML(active.name)}"><h1 class="ell">${escapeHTML(active.name)}</h1>${icon('ChevronDown',15)}</button>
    <div class="grow"></div>
    <button type="button" data-do="assistanceList" id="assistanceList" class="orange" aria-live="polite" hidden></button>
    <button type="button" data-do="runFailures" id="runFailures" class="danger" aria-live="polite" hidden></button>
    <div class="row saved" id="saved" title="${tr('保存在本机')}"></div>
    ${button('snap',icon('Camera',16)+`<span>${tr('快照')}</span>`,'btn snap','',tr('工作流快照'))}
    <div class="row run">${button('run',icon('Play',14)+`<span class="runlabel">${tr('运行工作流')}</span>`,'solid','',tr('运行工作流 · 创建 Agent 任务'))}${button('settings',icon('ChevronDown',15),'solid','',tr('执行模式 · ')+modes[active.mode])}</div>`)
  updateFailureCount()
  const choices=[tr('全部平台'),...platformIds().map(targetName)]
  const picker=choices.length>4||choices.join('').length>20
    ?`<select aria-label="${tr('筛选开发目标')}" id="platformFilter">${choices.map((name,i)=>`<option value="${i-1}" ${platform===i-1?'selected':''}>${escapeHTML(name)}</option>`).join('')}</select>`
    :choices.map((name,i)=>button('platform',escapeHTML(name),platform===i-1?'active':'',String(i-1))).join('')
  $('tools').innerHTML=`<div class="float platforms">${picker}</div>
    <div id="dock" class="float">
    ${button('select',icon('MousePointer2',17),'iconbtn '+(tool==='select'?'active':''),'',tr('选择与拖拽'))}
    ${button('box',icon('BoxSelect',17),'iconbtn '+(tool==='box'?'active':''),'',tr('框选 · Shift 拖动'))}
    ${button('hand',icon('Hand',17),'iconbtn '+(tool==='hand'?'active':''),'',tr('平移画布'))}
    <span class="vr"></span>${actionIcon('minus','Minus',tr('缩小'))}
    ${button('actual','<span id="scale">100%</span>','zoom','',tr('恢复 100%'))}
    ${actionIcon('plus','Plus',tr('放大'))}${actionIcon('fit','Scan',tr('适应画布'))}
    <span class="vr"></span>${actionIcon('layout','Network',tr('自动布局'))}
    ${button('map',icon('Map',17),'iconbtn '+(mapVisible()?'active':''),'',tr('切换小地图'))}</div>
    <div class="float">
     <button type="button" title="${tr('撤销')} ${shortcut('Z')}" aria-label="${tr('撤销')}" class="iconbtn" data-do="undo" ${undoStack.length?'':'disabled'}>${icon('Undo2')}</button>
     <button type="button" title="${tr('重做')} ${shortcut('Z',true)}" aria-label="${tr('重做')}" class="iconbtn" data-do="redo" ${redoStack.length?'':'disabled'}>${icon('Redo2')}</button>
     <span class="vr"></span>${button('add',icon('Plus',16)+`<span class="addtext">${tr('添加节点')}</span>`,'','',tr('添加节点'))}</div>`
  if($('platformFilter'))$('platformFilter').onchange=event=>{
    filterPlatform(Number(event.target.value))
  }
  board.classList.toggle('hand',tool==='hand')
  board.classList.toggle('boxing',tool==='box')
}


function filterPlatform(index){
  platform=index
  focused=-1
  render()
}

function stateOf(n,index){
  if(outsidePlatform(n))return 'skipped'
  if(platform>=0&&nodeRole(n,platform)==='仅参考')return 'reference'
  if(n.unconfigured)return 'unconfigured'
  const platforms=scope(n)
  if(!platforms.length)return 'skipped'
  const states=platforms.map(i=>displayState(n,i,index))
  if(states.every(s=>s==='done'))return 'done'
  if(states.includes('permission'))return 'permission'
  if(states.includes('assisting'))return 'assisting'
  if(states.includes('wip'))return 'wip'
  if(states.includes('failed'))return 'failed'
  if(states.includes('environment'))return 'environment'
  if(states.includes('verify'))return 'verify'
  if(states.includes('blocked'))return 'blocked'
  if(states.includes('waiting'))return 'waiting'
  return states.includes('queued')?'queued':'ready'
}
const labelState=localizedLabels({permission:'等待审批',assisting:'前台协助',skipped:'未参与',reference:'仅参考',waiting:'等待子任务',blocked:'已阻塞',environment:'环境阻塞',failed:'执行失败',queued:'待领取',unconfigured:'待配置',ready:'待执行',wip:'进行中',done:'已完成',verify:'待验收'})
const symbol={permission:'Clock3',assisting:'CircleDashed',unconfigured:'Circle',skipped:'Circle',reference:'Eye',waiting:'Clock3',blocked:'Clock3',environment:'CircleAlert',failed:'CircleAlert',queued:'Clock3',ready:'Circle',wip:'CircleDashed',done:'Check',verify:'Clock3'}
const stateColor={permission:'orange',assisting:'blue',skipped:'edge',reference:'quiet',waiting:'blue',blocked:'danger',environment:'orange',failed:'danger',queued:'blue',unconfigured:'edge',ready:'quiet',wip:'accent',done:'green',verify:'orange'}
const statusStyle={permission:'wait',assisting:'on',waiting:'on',blocked:'wait',environment:'wait',failed:'danger',queued:'on',ready:'',wip:'on',done:'good',verify:'wait'}
function stateIcon(state){
  return `<span title="${labelState[state]}" class="state ${state} ${stateColor[state]}">${icon(symbol[state],17)}</span>`
}
function platformRow(n,platforms,index){
  const shown=platforms.length>3?platforms.slice(0,2):platforms
  const more=platforms.slice(shown.length)
  const detail=more.map(i=>platformName(i)+' · '+(nodeRole(n,i)==='仅参考'?tr('仅参考'):labelState[displayState(n,i,index)])).join('\n')
  return `<div class="ends">${shown.map(i=>{
    const key=displayState(n,i,index)
    const ref=nodeRole(n,i)==='仅参考'
    const color=ref?'quiet':stateColor[key]
    const status=ref?tr('仅参考'):labelState[key]
    return `<span title="${platformName(i)} · ${status}">
      ${icon(ref?'Eye':symbol[key],13).replace('icon ','icon '+color+' ')}
      <span class="ell">${platformName(i)}${platforms.length===1?' · '+status:''}</span></span>`
  }).join('')}${more.length?`<span class="more-targets" title="${escapeHTML(detail)}">+${more.length}</span>`:''}</div>`
}

function card(n){
  const plans=visiblePlans(n)
  const grouped=plans.length>1
  const expanded=grouped&&expandedPlans.has(n.id)
  const state=stateOf(n)
  const last=!active.edges.some(e=>e[0]===n.id)
  const heading=`${badge(n)}<div class="name grow" title="${escapeHTML(nodeLabel(n))} ${tr('· 双击重命名')}">${escapeHTML(nodeLabel(n))}</div>`
  let content
  if(n.unconfigured){
    content=`<div class="row">${heading}${tag(tr('待配置'),'wait')}</div>
      <div class="desc row">${ell(n.solution.trim()||tr('待填写实现方案'))}</div>
      <div class="ends">${button('locate',icon('FilePenLine',14)+tr('配置节点'),'link',n.id)}
         <span>${tr('暂不执行')}</span></div>`
  }else if(grouped){
    content=planGroup(n,plans,heading,expanded)
  }else{
    const index=shownIndex(n)
    content=`<div class="row">${heading}${stateIcon(state)}</div>
      <div class="desc row"><span class="ell grow">${tr('方案')} ${planLetter(n,index)} · ${escapeHTML(n.plans[index].title)}</span></div>
      ${subflowCard(n,n.plans[index])}
      ${platformRow(n,visiblePlatforms(n))}
      <div class="details">${escapeHTML(agentName(cardAgent(n)))} · ${labelState[state]} · ${tr('{0} 项验收',n.checks.length)}</div>`
  }
  return `<article data-node="${n.id}" data-state="${state}" tabindex="0" aria-label="${escapeHTML(nodeLabel(n))} ${labelState[state]}"
      style="${cardSizeStyle(n,expanded)}"
      class="node ${outsidePlatform(n)?'outside-platform':''} ${isSelected(n.id)?'selected':''} ${grouped?'plan-group':''} ${expanded?'expanded':''} ${n.unconfigured?'unconfigured':''}">
      <button class="port in" title="${tr('拖到这里建立依赖')}" aria-label="${tr('输入端口')}"></button>
      ${content}
      <button type="button" class="resize-grip" title="${tr('拖动调整大小，点按适应标题')}" aria-label="${tr('调整卡片大小，点按适应标题')}"></button>
      <button class="port out" title="${tr('拖到节点建立依赖，或拖到空白处创建后续节点')}" aria-label="${tr('输出端口')}"></button>
      ${last?button('append',icon('Plus',16),'node-add',n.id,tr('添加后续节点')):''}</article>`
}
// Use the rendered card bounds, including expanded plans and dragged positions.
function routingRows(boxes=frames){
  const rows=[]
  const margin=columnGap/2
  for(const box of [...boxes.values()].sort((a,b)=>a.y-b.y)){
    let row=rows.at(-1)
    if(!row||box.y>=row.bottom+24){
      row={top:box.y,bottom:box.y,blocks:[]}
      rows.push(row)
    }
    row.bottom=Math.max(row.bottom,box.y+box.h+box.tail)
    row.blocks.push({left:box.x-margin,right:box.x+box.w+margin})
  }
  // Merge gaps too narrow for a wire and its insertion button.
  for(const row of rows){
    const blocks=[]
    for(const block of row.blocks.sort((a,b)=>a.left-b.left)){
      const last=blocks.at(-1)
      if(last&&block.left<last.right)last.right=Math.max(last.right,block.right)
      else blocks.push(block)
    }
    row.blocks=blocks
  }
  return rows
}
function bend(x1,y1,x2,y2){
  if(x1===x2)return `V${y2}`
  const dist=Math.max(30,Math.abs(y2-y1)*.67)
  return `C${x1} ${y1+dist},${x2} ${y2-dist},${x2} ${y2}`
}
function curve(start,end,rows){
  const x1=start.x+start.w/2,y1=start.y+start.h
  const x2=end.x+end.w/2,y2=end.y
  const exit=y1+start.below,entry=y2-end.above
  let path=`M${x1} ${y1}`
  if(entry-exit<24)return path+' '+bend(x1,y1,x2,y2)
  let x=x1,y=exit
  for(const row of rows){
    if(row.top>=entry)break
    if(row.top<=exit||row.bottom>=entry)continue
    // Cross each intervening row vertically. Only turn in the gaps between rows.
    const ratio=((row.top+row.bottom)/2-exit)/(entry-exit)
    let lane=x1+(x2-x1)*ratio
    const block=row.blocks.find(b=>b.left<lane&&lane<b.right)
    if(block){
      const left=lane-block.left,right=block.right-lane
      const passLeft=left<right||(left===right&&x1<=x2)
      lane=passLeft?block.left:block.right
    }
    path+=` V${y} ${bend(x,y,lane,row.top)}`
    x=lane
    y=row.bottom
  }
  // Let the bypass join the destination below links from the last skipped row.
  if(y>exit)y+=Math.min(24,(entry-y)/4)
  return path+` V${y} ${bend(x,y,x2,entry)} V${y2}`
}
function wires(){
  const paths=[]
  const rows=routingRows()
  active.edges.forEach(([a,b],i)=>{
    const start=frames.get(a),end=frames.get(b)
    const d=curve(start,end,rows)
    const pending=getNode(b).unconfigured||['ready','unconfigured','failed','environment'].includes(stateOf(getNode(a)))
    paths.push(`<g class="connection ${outsidePlatform(getNode(a))&&outsidePlatform(getNode(b))?'inactive':''}">
      <path class="hit" d="${d}" data-do="edge" data-id="${i}"><title>${tr('编辑依赖关系')}</title></path>
      <path pointer-events="none" class="wire ${isSelected(a)||isSelected(b)?'focus':''} ${pending?'pending':''}" d="${d}"/>
    </g>`)
  })
  $('lines').innerHTML=paths.join('')+'<path pointer-events="none" class="wire focus pending" id="previewWire"/>'
  drawGroups()
}
function draw(placement=null){
  $('emptyCanvas').hidden=active.nodes.length>0
  $('nodes').innerHTML=active.nodes.map(card).join('')
  reflowCards(placement)
  applyView()
}
function reflowCards(placement=null){
  measureCards()
  if(placement){
    // Row offsets depend on the new edge and the height of parallel plans.
    const frame=frames.get(selected),n=currentNode()
    n.x=placement.x-frame.dx
    n.y=placement.y-frame.dy
    positionCard(n)
  }
  spaceWideCards()
  wires()
}
function refreshCardName(n){
  const {el,h}=frames.get(n.id)
  const name=el.querySelector('.name')
  name.textContent=nodeLabel(n)
  name.title=nodeLabel(n)+tr(' · 双击重命名')
  el.setAttribute('aria-label',nodeLabel(n)+' '+labelState[stateOf(n)])
  if(el.offsetHeight!==h){
    reflowCards()
    paintMap()
  }
}
function descendants(id){
  const visited=new Set()
  function visit(key){
    for(const [a,b] of active.edges)if(a===key&&!visited.has(b)){
      visited.add(b)
      visit(b)
    }
  }
  visit(id)
  return Array.from(visited,getNode)
}
function notesMockup(index){
  const notes = [tr('阅读摘录'), tr('旅行清单'), tr('植物观察'), tr('周末计划')]
  const items = notes.map(title => `<span>${icon('FileSearch',14)}${escapeHTML(title)}</span>`).join('')
  return `<div class="notes-sample${index===1?' grid':''}" aria-label="${tr('笔记布局示例')}">${items}</div>`
}
function property(shape,label,value,action){
  return `<div class="prop"><span class="muted row">${icon(shape,15)}${label}</span>${button(action,ell(value)+icon('ChevronRight',14))}</div>`
}
const header=(text,action='')=>`<div class="between sectionhead"><h3>${text}</h3>${action}</div>`
function plansPane(n){
  const order=visiblePlans(n).sort((a,b)=>Number(b.index===planIndex(n))-Number(a.index===planIndex(n))||b.index-a.index)
  const refs=platform>=0&&nodeRole(n,platform)!=='开发'
  const history=order.map(({plan:p,index:i,live,label,platforms,available})=>{
    const draft=p.draft
    const candidate=candidatePlatforms(n,p)
    if(p.unconfigured)return `<section class="version">
      <div class="between"><span class="row grow"><span class="letter">${planLetter(n,i)}</span><b class="ell">${escapeHTML(planTitle(p))}</b></span>${tag(label,'wait')}</div>
      ${button('editPlan',icon('FilePenLine',13)+tr('继续配置'),'link',String(i))}</section>`
    const picked=i===focused
    const info=platform<0&&(draft||platforms.length<visiblePlatforms(n).length)?platformLabel(platforms):''
    return `<section class="version ${live?'live':''} ${picked&&!live?'focused':''}">
      <div class="between"><span class="row grow"><span class="letter">${planLetter(n,i)}</span><b class="ell">${escapeHTML(p.title)}</b></span>${tag(label,live?'good':draft?'wait':'')}
        ${!draft&&!live&&!p.abandoned&&available.length?button('rollback',icon('RotateCcw',13)+tr('回退'),'link',String(i)):''}</div>
      ${info?`<small class="quiet">${info}</small>`:''}
      ${live||draft||picked?`<p>${escapeHTML(p.description)}</p>`:''}
      ${p.note&&(live||picked)?`<p class="plan-note">${tr('备注')}　${escapeHTML(p.note)}</p>`:''}
      ${i===planIndex(n)?figureTools(n,i):live?planPreview(n,i):''}
      ${subflowAction(n,i)}
      ${live?planActions(n,i):''}
      ${draft||candidate.length?`<div class="between">
        ${draft?button('drop',tr('放弃'),'link danger',String(i)):''}
        ${candidate.length?button('runCandidate',tr('执行候选方案'),'link',String(i)):''}</div>`:''}
      ${live&&available.length?button('rollback',tr('恢复到 ')+platformLabel(available),'link',String(i)):''}
    </section>`
  }).join('')
  const downstream=descendants(n.id)
  const running=flowRuns(n).filter(r=>openRun(r)&&scope(n).includes(platformIds().indexOf(r.platform)))
  return `${running.length?`<div class="sec col">${running.map(runCard).join('')}</div>`:''}${taskDefinitionPanel(n)}<div class="sec">
    ${header(tr('方案版本'),order.filter(entry=>!entry.plan.unconfigured).length>1?button('compare',icon('Columns2',14)+tr('对比方案'),'link'):'')}
    ${history||`<div class="empty">${tr('该平台未参与此节点')}</div>`}
    ${refs?tag(platformName(platform)+' · '+tr(nodeRole(n,platform))):button('parallel',icon('GitBranchPlus',15)+tr('新建平行方案'),'new-plan full')}
    </div>
    <div class="sec">${header(tr('执行配置'),button('configure',icon('SlidersHorizontal',14),'link','',tr('配置节点')))}
    ${property('Layers',tr('开发对象'),platformLabel(targets(n))+(n.targetRoles?'':tr(' · 继承')),'configure')}
    ${property('Bot',tr('执行 Agent'),n.agent,'configure')}
    ${property('ListChecks',tr('验收规则'),n.checks.length+tr(' 项')+(n.acceptance?' · '+(n.acceptance.reviewer||tr('逐项自检')):''),'configure')}
    ${property('Workflow',tr('影响范围'),downstream.length+tr(' 个下游节点'),'impact')}
    </div>
    <div class="sec">${header(tr('平台进度'),button('configure',tr('配置'),'link'))}
    ${visiblePlatforms(n).map(p=>`<div class="prop">${platformName(p)} ${tag(nodeRole(n,p)==='仅参考'?tr('仅参考'):labelState[displayState(n,p)],statusStyle[displayState(n,p)])}</div>`).join('')}</div>`
}
function codePane(n){
  if(outsidePlatform(n))return `<div class="empty">${tr('此节点未参与 {0} 开发',platformName(platform))}</div>`
  const i=planIndex(n)
  const plans=visiblePlans(n).filter(entry=>!entry.plan.unconfigured)
  const plan=n.plans[i]
  const target=codePlatform(plan)
  const reported=agentFiles(n,plan,target)
  const files=codeFiles(plan,target)
  return `<div class="stack">${codeHeader(plan,target)}
    <div class="pill">${plans.map(({index:j})=>button('codeVersion',tr('方案 ')+planLetter(n,j),j===i?'chosen':'',String(j))).join('')}</div>
    ${reported}
    ${files}
    ${!files&&!reported?`<p class="note">${tr('关联源文件后可查看关键改动行。')}</p>`:''}
    <div><h3>${tr('实现说明')}</h3><p class="muted small">${escapeHTML(plan.description)}</p></div>
    ${button('handoff',icon('Download')+tr('导出 Agent 交接记录'),'btn')}</div>`
}
const eventList=items=>items.map(h=>`<div class="log"><h3>${escapeHTML(h.label)}</h3><p>${escapeHTML(h.note)}</p><small>${escapeHTML(h.time)}</small></div>`).join('')||`<div class="empty">${tr('暂时没有执行记录')}</div>`
function inspect(){
  const n=currentNode()
  syncComposer()
  if(multi.size)return inspectSelection()
  if(!n){
    $('inspector').innerHTML=`<div class="inspect-head between">
      <span class="inspect-title">${tr('当前工作流')}</span>${actionIcon('hide','X',tr('关闭详情'))}</div>
      <div class="scroll stack">
        <div class="col"><h2 class="workflow-name">${escapeHTML(active.name)}</h2>
          <div class="row workflow-tags">${tag(categoryName(flowCategory(active)),'on')}${tag(modes[active.mode])}${active.enhancement==='swarm'?tag('Swarm','on'):''}</div>
        </div>
        ${splitRule(active)?`<div class="col"><h3>${tr('任务划分规则')}</h3><p class="note split-rule">${escapeHTML(splitRule(active))}</p></div>`:''}
        <div class="col">
          <div class="between"><h3>${active.nodes.length} ${tr('个节点')}</h3>${tag(active.edges.length+tr(' 条连线'))}</div>
          ${active.nodes.map(item=>{
            const state=stateOf(item)
            return button('locate',badge(item,15)+ell(nodeLabel(item))+tag(labelState[state],statusStyle[state]),'item selection-item',item.id)
          }).join('')}
        </div>
      </div>`
    return
  }
  if(n.unconfigured)return inspectDraft(n)
  const entry=visiblePlans(n).find(p=>p.index===focused)
  if(entry?.plan.unconfigured)return inspectPlanDraft(n,entry)
  const state=stateOf(n)
  const status=entry&&!entry.live?tag(entry.label,entry.plan.draft?'wait':''):tag(labelState[state],statusStyle[state])
  $('inspector').innerHTML=`<div class="inspect-head">
    <div class="between"><span class="inspect-title">${tr('节点详情')}</span><div class="row">
    ${actionIcon('configure','Ellipsis',tr('编辑节点'))}${actionIcon('hide','X',tr('关闭详情'))}</div></div>
    <div class="row node-heading">${badge(n,21)}<h2 class="grow ell">${escapeHTML(n.name)}</h2>${status}</div>
    </div>
    <div class="tabs">${[tr('方案'),tr('关键代码'),tr('执行记录')].map((name,i)=>button('tab',name,tab===i?'chosen':'',String(i))).join('')}</div>
    <div class="scroll">${tab===0?nodeFailures(n):''}${[()=>plansPane(n),()=>codePane(n),()=>runHistory(n)][tab]()}</div>`
  if(tab===1&&!outsidePlatform(n))prepareCodePane(n)
}
function render(refit=false,placement=null){
  hideCanvasMenu()
  hideProjectGroups()
  shell()
  if(!active){
    hideWireInsert()
    frames.clear()
    for(const id of ['tools','nodes','groups','lines','inspector'])$(id).replaceChildren()
    return save()
  }
  if(!multi.has(selected))multi.clear()
  if(selected!==null&&!currentNode())selected=active.nodes[0]?.id??null
  if(!active.arranged)layout(active)
  draw(placement);inspect();save()
  if(refit){
    fit()
    if(currentNode()?.plans[focused]?.unconfigured)revealPlan(selected,true)
  }
}
function switchFlow(flow,fromSidebar=false){
  if(flow===undefined||flow?.archivedAt)return
  clearTimeout(sidebarCloseTimer)
  if(fromSidebar&&app.classList.contains('reveal')){
    // Let the floating sidebar receive the second click before closing.
    sidebarCloseTimer=setTimeout(closeFloatingSidebar,500)
  }else closeFloatingSidebar()
  if(flow&&flow===active)return
  hideProposal()
  multi.clear()
  active=flow;data.current=active?.id??null
  selected=active?.nodes[0]?.id??null
  tool='select'
  undoStack=[];redoStack=[];platform=-1;tab=0;focused=-1
  if(flow)revealWorkflow(flow)
  const restored=restoreCamera()
  render(!restored)
  if(!fromSidebar)$('sidebar').querySelector('[aria-current="page"]')?.scrollIntoView({block:'nearest'})
}
function chooseNode(id,index=-1){
  multi.clear()
  selected=id;focused=index;tab=0
  if(id===null){
    cardTap=null
    return render()
  }
  const adjust=hiddenInfo
  hiddenInfo=false
  render()
  if(adjust)revealNode(id)
}
function connectionIssue(a,b){
  if(a===b)return tr('无法连接自身')
  if(active.edges.some(([x,y])=>x===a&&y===b))return tr('已存在这条连线')
  if(descendants(b).some(n=>n.id===a))return tr('会形成循环依赖')
  return ''
}
function connect(a,b){
  if(!a||!b)return
  const issue=connectionIssue(a,b)
  if(issue)return toast(issue)
  modifyWorkflow({Connect:[a,b]},()=>render())
}


const field=(label,content)=>`<label class="field">${label}${content}</label>`
const textInput=(name,value='',hint='')=>`<input required maxlength="72" autocomplete="off" name="${name}" value="${escapeHTML(value)}" placeholder="${escapeHTML(hint)}">`
const selectBox=(name,choices,value,min=0)=>`<select name="${name}">${choices.map((c,i)=>`<option value="${i}" ${i===value?'selected':''} ${i<min?'disabled':''}>${escapeHTML(choices===roleOptions||choices===appearances?tr(c):c)}</option>`).join('')}</select>`
function agentSelect(current,automatic){
  const options=[...new Set([...agents,projectConfig.defaultAgent,current].filter(Boolean))]
  return `<select name="agent"><option value="">${escapeHTML(automatic)}</option>${options.map(agent=>`<option value="${escapeHTML(agent)}" ${agent===current?'selected':''}>${escapeHTML(agent)}</option>`).join('')}</select>`
}
function dialog(title,content,confirm='',callback=null,wide=false){
  hideCanvasMenu()
  hideProjectGroups()
  modal.classList.toggle('wide',wide)
  modal.innerHTML=`<form><header class="between"><h2 class="ell">${escapeHTML(title)}</h2>${actionIcon('close','X',tr('关闭'))}</header>
    <div class="scroll stack">${content}<div class="error" id="error" role="alert"></div></div>
    ${confirm?`<footer>${button('close',tr('取消'),'btn')}<button class="btn solid" type="submit">${escapeHTML(confirm)}</button></footer>`:''}</form>`
  modalSubmit=callback
  if(!modal.open)modal.showModal()
  modal.querySelector('.scroll').scrollTop=0
  const input=modal.querySelector('input[type="text"],input:not([type]),textarea')
  if(input)input.focus()
  else modal.querySelector('header button').blur()
}
function fail(msg){
  $('error').textContent=msg
  $('error').scrollIntoView({block:'nearest'})
}
function finish(msg,refit=false){
  modal.close()
  render(refit)
  if(msg)toast(msg)
}
modal.addEventListener('submit',event=>{
  event.preventDefault()
  if(!modalSubmit)return
  const form=new FormData(event.target)
  for(const el of event.target.querySelectorAll('[required]:enabled'))if(!el.value.trim())return fail(tr('请填写完整内容'))
  modalSubmit(form)
})
modal.addEventListener('click',event=>{
  if(event.target===modal)modal.close()
})
const roleOptions=['开发','仅参考','跳过']
function roleFields(roles,ids,limits){
  return `<div class="col"><h3>${tr('平台参与方式')}</h3>${ids.map((id,i)=>`<label class="between small target-role">
    <span class="ell" title="${escapeHTML(id)}">${escapeHTML(targetName(id))}</span>
    ${selectBox('role'+i,roleOptions,roleOptions.indexOf(roles[i]),roleOptions.indexOf(limits?.[i]))}</label>`).join('')}</div>`
}
const rolesFrom=(form,ids)=>ids.map((_,i)=>roleOptions[+form.get('role'+i)])

function flowNameTaken(name,exceptId=null){
  const key=name.trim().normalize()
  if(exceptId&&data.flows.find(flow=>flow.id===exceptId)?.parent)return false
  return data.flows.some(flow=>!flow.parent&&!flow.archivedAt&&flow.id!==exceptId&&flow.name.trim().normalize()===key)
}
function suggestFlowName(name,suffix){
  for(let i=1;;i++){
    const ending=i===1?suffix:suffix+' '+i
    const stem=name.slice(0,72-ending.length).replace(/[\uD800-\uDBFF]$/,'').trimEnd()
    const candidate=stem+ending
    if(!flowNameTaken(candidate))return candidate
  }
}

function renameFlow(id){
  const flow=data.flows.find(f=>f.id===id&&!f.archivedAt)
  if(!flow)return
  dialog(tr('重命名工作流'),field(tr('工作流名称'),textInput('title',flow.name)),tr('保存'),form=>{
    const name=form.get('title').trim()
    if(name===flow.name)return modal.close()
    if(flowNameTaken(name,id))return fail(tr('已有同名工作流'))
    applyEdit({Modify:{workflow:id,change:{Workflow:{name}}}},()=>finish(tr('工作流已重命名')),active===flow)
  })
  modal.querySelector('input').select()
}

function deleteFlow(id){
  const flow=data.flows.find(f=>f.id===id&&!f.archivedAt)
  if(!flow)return
  const current=flowPath(active).includes(flow)
  const children=data.flows.filter(item=>item!==flow&&flowPath(item).includes(flow))
  dialog(tr('删除工作流'),`<p class="archive-note">${tr('永久删除「')}${escapeHTML(flow.name)}」？</p>
    ${children.length?`<p class="danger">${tr('同时删除全部')} `+children.length+` ${tr('个子工作流及其运行记录。')}</p>`:''}
    <p class="note">${tr('将一并删除')} ${flow.nodes.length} ${tr('个节点及其方案、快照、发布版本和运行记录。此操作无法撤销，项目源文件会保留。')}</p>`,tr('永久删除'),()=>{
    applyEdit({Delete:{workflow:id}},()=>{
      modal.close()
      turns.delete(id)
      for(const key of promptDrafts.keys())if(key.startsWith(id+':'))promptDrafts.delete(key)
      for(const n of flow.nodes)expandedPlans.delete(n.id)
      try{localStorage.removeItem(cameraKey(id))}catch{}
      if(current)switchFlow(data.flows.find(item=>item.id===flow.parent?.workflow)??data.flows.find(item=>!item.parent&&!item.archivedAt)??null)
      else render()
      toast(tr('工作流已删除'))
    })
  })
  modal.querySelector('[type=submit]').classList.add('destructive')
  modal.querySelector('footer [data-do=close]').focus()
}

function archiveFlow(id){
  const flow=data.flows.find(f=>f.id===id&&!f.archivedAt)
  if(!flow)return
  dialog(tr('归档工作流'),`<p class="archive-note">${tr('将「')}${escapeHTML(flow.name)}${tr('」移到「已归档」？')}</p>
    <p class="note">${tr('子工作流随主工作流一起归档，保留节点、方案、快照和执行记录。原名称可以重新使用，之后可从侧栏恢复。')}</p>`,tr('归档'),()=>{
    applyEdit({Archive:{workflow:id}},()=>{
      modal.close()
      if(active?.archivedAt)switchFlow(data.flows.find(item=>!item.parent&&!item.archivedAt)??null)
      else render()
      toast(tr('工作流已归档'))
    })
  })
}
function showArchives(){
  const archived=data.flows.filter(flow=>!flow.parent&&flow.archivedAt).sort((a,b)=>b.archivedAt-a.archivedAt)
  const rows=archived.map(flow=>{
    const date=new Date(flow.archivedAt).toLocaleString(appLocale,{hour12:false})
    const titles=flow.nodes.slice(0,3).map(node=>node.name.trim()||tr('待配置')).join(tr('、'))
    return `<div class="box between archived-flow">
      <div class="grow">
        <div class="row"><h3>${escapeHTML(flow.name)}</h3>${flowNameTaken(flow.name)?tag(tr('名称已占用'),'wait'):''}</div>
        <div class="small muted">${escapeHTML(categoryName(flowCategory(flow)))} · ${flow.nodes.length} ${tr('个节点 ·')} ${date} ${tr('归档')}</div>
        ${titles?'<div class="small ell">'+escapeHTML(titles)+(flow.nodes.length>3?'…':'')+'</div>':''}
      </div>
      ${button('unarchive',icon('RotateCcw',14)+tr('恢复'),'btn',flow.id)}
    </div>`
  })
  dialog(tr('已归档工作流'),rows.length?rows.join(''):`<p class="empty">${tr('暂无已归档的工作流')}</p>`,'',null,true)
}
function restoreArchive(id){
  const flow=data.flows.find(f=>f.id===id&&f.archivedAt)
  if(!flow)return
  function restoreAs(name){
    if(flowNameTaken(name))return fail(tr('已有同名工作流，请换一个名称'))
    applyEdit({Restore:{workflow:id,name}},()=>{
      modal.close()
      switchFlow(data.flows.find(item=>item.id===id))
      toast(tr('工作流已恢复'))
    })
  }
  if(!flowNameTaken(flow.name))return restoreAs(flow.name)
  const suggestion=suggestFlowName(flow.name,tr(' · 恢复'))
  dialog(tr('重命名并恢复'),`<p class="archive-note">${tr('已有工作流使用「')}${escapeHTML(flow.name)}${tr('」。请确认这份归档恢复后的名称。')}</p>
    ${field(tr('恢复后的工作流名称'),textInput('title',suggestion))}`,tr('恢复工作流'),form=>restoreAs(form.get('title').trim()))
  modal.querySelector('input').select()
}
function worktreeField(mode,inherit=false){
  const options={isolated:tr('按任务独立'),shared:tr('同仓串行共享')}
  const choices=inherit?{inherit:tr('继承工作流'),...options}:options
  return field(tr('Git 工作树策略'),`<select name="worktreeMode">${ruleOptions(choices,mode||(inherit?'inherit':'isolated'))}</select>`)
}
function setup(create,categoryId){
  if(storage.noGroup)return editProjectGroup()
  const settings=create?{}:active
  const initialCategory=create?categoryId||defaultCategory().id:flowCategory(active).id
  const swarm=settings.enhancement==='swarm'
  const ids=create?projectConfig.platforms:active.platforms
  const additions=create||active.parent?[]:projectConfig.platforms.filter(id=>!ids.includes(id))
  dialog(create?tr('新建工作流'):tr('工作流设置'),`
    ${field(tr('工作流名称'),textInput('title',create?'':active.name,tr('例如，通知中心改版')))}
    <div class="two">${field(tr('工作流组别'),categorySelect(initialCategory))}${field(tr('执行模式'),selectBox('mode',modes,create?1:active.mode))}</div>
    <div class="col">
      ${field(tr('任务划分规则'),`<textarea name="splitRule" rows="3" maxlength="4000">${escapeHTML(settings.splitRule??'')}</textarea>`)}
      <span class="note">${tr('留空沿用组别规则，填写后仅对当前工作流生效。')}</span>
    </div>
    ${field(tr('增强模式'),selectBox('enhancement',[tr('普通'),tr('Swarm 并行执行')],swarm?1:0))}
    ${worktreeField(settings.worktreeMode)}
    <p class="note">${tr('同一任务在开发、验收和返工时复用工作树。共享时，同一工作流、平台和仓库的任务依次执行，适合多场景测试。新设置对后续入队的任务生效。')}</p>
    <section id="swarmSettings" ${swarm?'':'hidden'}>
      ${sourcePolicyField(settings,true)}
      <p class="note">${tr('原生子代理由在线总 Agent 委派。来源设置用于开发和返工，独立验收使用新会话。')}</p>
      ${concurrencyFields(settings,true)}
      <p class="note">${tr('留空沿用项目组额度。所有实例共享工作流的并发名额。Git 任务可在独立工作区同仓并行，普通目录写入范围重叠时排队。')}</p>
    </section>
    ${create?field(tr('初始画布'),selectBox('seed',[tr('空白画布'),tr('从一个空白节点开始'),tr('按需求类型生成示例')],0)):''}
    ${!create&&!active.parent?field(tr('子工作流最大深度'),`<input type="number" name="depth" min="1" max="10" required value="${active.maxSubflowDepth??3}">`):''}
    ${roleFields(create?projectRoles(projectConfig):active.roles,ids,create?null:parentScope(active)?.roles)}
    ${additions.length?`<div class="col"><h3>${tr('追加项目组开发目标')}</h3>
      ${additions.map(id=>`<div class="between append-target">
        <label class="check"><input type="checkbox" name="appendTarget" value="${id}">${targetName(id)}</label>
        ${selectBox('appendRole-'+id,roleOptions,active.nodes.length?2:0)}
      </div>`).join('')}
      <span class="note">${tr('只给个别节点追加目标时，将默认角色设为「跳过」，再到节点中自定义开发对象。')}</span></div>`:''}
    ${create?'':`<div class="two">${field(tr('应用外观'),selectBox('theme',appearances,appearances.indexOf(appAppearance)))}<div class="col"><h3>${tr('所属项目组')}</h3><span class="ell">${escapeHTML(data.project)}</span></div></div>
    ${mainAgentFields()}`}
    ${assistanceFields(create?{}:effectiveAssistance(active),!create&&active.parent&&!active.assistance&&!active.mainAgent)}`,
    create?tr('创建工作流'):tr('保存设置'),form=>{
      const added=form.getAll('appendTarget')
      const platforms=[...ids,...added]
      const roles=[...rolesFrom(form,ids),...added.map(id=>roleOptions[+form.get('appendRole-'+id)])]
      const name=form.get('title').trim(),mode=+form.get('mode')
      const categoryId=form.get('categoryId')
      const rule=form.get('splitRule').trim()
      if(!roles.includes('开发'))return fail(tr('请至少选择一个开发平台'))
      if(flowNameTaken(name,create?null:active.id))return fail(tr('已有同名工作流'))
      const config={name,platforms,categoryId,mode:['manual','semi','auto'][mode],roles}
      if(form.get('worktreeMode')!==(settings.worktreeMode??'isolated'))config.worktreeMode=form.get('worktreeMode')
      if(rule!==(settings.splitRule??''))config.splitRule=rule
      const prior=create?defaultAssistance:effectiveAssistance(active)
      const assistance=readAssistance(form,prior)
      if(!assistance)return
      if(prior.verificationSession&&assistance.verificationSession&&
          ['provider','sessionId','cwd'].every(key=>prior.verificationSession[key]===assistance.verificationSession[key])){
        assistance.verificationSession=prior.verificationSession
      }
      const policyKeys=[...Object.keys(defaultAssistance),'verificationSession']
      if(policyKeys.some(key=>JSON.stringify(assistance[key])!==JSON.stringify(prior[key])))config.assistance=assistance
      config.enhancement=+form.get('enhancement')?'swarm':'normal'
      const sourcePolicy=form.get('sourcePolicy')
      if(sourcePolicy!==(settings.sourcePolicy??'inherit'))config.sourcePolicy=sourcePolicy
      const limits={}
      for(const key of swarmLimits){
        const value=+form.get(key)
        if(value)limits[key]=value
        if(value!==(settings[key]??0))config[key]=value
      }
      if(form.has('depth')&&+form.get('depth')!==(active.maxSubflowDepth??3))config.maxSubflowDepth=+form.get('depth')
      if(create){
        const seed=Number(form.get('seed'))
        const open=flow=>{
          modal.close()
          switchFlow(flow)
          toast(tr('工作流已创建'))
          if(!flow.nodes.length)focusPrompt()
        }
        if(seed===2){
          const flow={...template(name,Number(categoryId==='technical')),categoryId,mode,roles,enhancement:config.enhancement,...limits}
          if(config.assistance)flow.assistance=config.assistance
          if(config.worktreeMode)flow.worktreeMode=config.worktreeMode
          if(sourcePolicy!=='inherit')flow.sourcePolicy=sourcePolicy
          data.flows.push(flow)
          return open(flow)
        }
        const nodes=seed===1?[{key:'first'}]:[]
        return applyEdit({Generate:{...config,nodes}},result=>open(data.flows.find(f=>f.id===result.workflow)))
      }
      const appearance=appearances[+form.get('theme')]
      const session=readMainAgent(form)
      if(session===undefined)return
      const bindingChanged=JSON.stringify(session)!==JSON.stringify(active.mainAgent??null)
      const configChanged=config.assistance!=null||added.length>0||config.maxSubflowDepth!=null||name!==active.name||categoryId!==initialCategory||config.splitRule!=null||mode!==active.mode||
        config.enhancement!==(active.enhancement??'normal')||config.sourcePolicy!=null||config.worktreeMode!=null||swarmLimits.some(key=>key in config)||
        roles.some((role,i)=>role!==active.roles[i])
      if(!bindingChanged&&!configChanged){
        setAppearance(appearance)
        return finish(tr('工作流设置已保存'))
      }
      const edit=bindingChanged?{Agent:{workflow:active.id,session,config}}:{Modify:{workflow:active.id,change:{Workflow:config}}}
      applyEdit(edit,()=>{
        setAppearance(appearance)
        platform=-1;focused=-1
        revealWorkflow(active)
        if(bindingChanged){
          delete data.composerAgents?.[active.id]
          clearPreview()
        }
        finish(tr('工作流设置已保存'),true)
      },configChanged)
    })
  modal.querySelector('[name="enhancement"]').onchange=event=>{
    $('swarmSettings').hidden=event.target.value!=='1'
  }
  wireSplitRule()
  if(!create)wireMainAgentFields()
  wireAssistanceFields()
  if(!create)showWorkflowGrants(settings.id)
}
const acceptanceModes=localizedLabels({basic:'人工确认',manual:'逐项自检后人工确认',agent:'独立验收后人工确认',auto:'独立验收后自动生效'})
const evidenceKinds=localizedLabels({text:'文字',log:'日志',screenshot:'截图',report:'测试报告'})
function acceptanceLabel(node){
  const policy=node.acceptance
  if(!policy)return acceptanceModes.basic
  const manual=(node.workflowMode??active?.mode)!==2||node.checks.includes('人工确认')
  const mode=policy.mode==='auto'&&manual?'agent':policy.mode
  return (mode==='manual'?'':policy.reviewer+' · ')+acceptanceModes[mode]
}
function directoryFields(n,id,paths){
  const selected=n.targetDirectories?.[id]
  if(paths.length<2&&!selected)return ''
  const options=[...new Set([...paths,...(selected||[])])]
  return `<details class="target-directories" ${selected?'open':''}>
    <summary>${tr('选择工程目录')}</summary>
    <input type="hidden" name="limit-${id}" value="1">
    ${options.map(path=>`<label class="check">
      <input type="checkbox" name="directory-${id}" value="${escapeHTML(path)}" ${!selected||selected.includes(path)?'checked':''}>
      <span class="${paths.includes(path)?'muted':'danger'}">${escapeHTML(path)}${paths.includes(path)?'':tr('（绑定已移除）')}</span>
    </label>`).join('')}
  </details>`
}
function nodeTargetFields(n){
  const ids=[...platformIds()]
  const limits=parentScope(active)
  if(projectConfig.bindings.some(b=>b.platform==='shared')||n.targetRoles?.shared)ids.push('shared')
  const rows=ids.map((id,i)=>{
    const shared=id==='shared'
    const limit=shared?limits?.shared:limits?.roles[i]
    const role=shared?(n.targetRoles?n.targetRoles.shared??'跳过':limit??'开发'):nodeRole(n,i)
    const allowed=limits?.directories[id]
    const bindings=projectConfig.bindings.filter(b=>b.platform===id&&(!allowed||allowed.includes(b.directory)))
    const paths=bindings.map(b=>b.directory)
    const names=paths.map(path=>path.split(/[\\/]/).filter(Boolean).at(-1)).join(tr('、'))
    const label=shared?tr('公共工程'):targetName(id)
    return `<div class="node-target"><label class="between target-role">
      <span class="ell" title="${escapeHTML(paths.join('\n'))}">${escapeHTML(label)}
        ${names?`<small class="ell muted">${escapeHTML(names)}</small>`:''}</span>
      ${selectBox('targetRole-'+id,shared?[tr('可写'),tr('仅参考'),tr('跳过')]:roleOptions,roleOptions.indexOf(role),roleOptions.indexOf(limit))}
    </label>${directoryFields(n,id,paths)}</div>`
  })
  return `<section class="node-targets col">
    <div class="between"><h3>${tr('开发对象')}</h3>
      <label class="check"><input type="checkbox" name="inheritTargets" ${n.targetRoles?'':'checked'}>${tr('继承工作流')}</label>
    </div>
    <div class="target-summary small muted">${platformLabel(indices(active.roles).filter(i=>active.roles[i]==='开发'))}</div>
    <div class="custom-targets col">${rows.join('')}</div>
  </section>`
}
function readTargetRoles(form){
  if(form.has('inheritTargets'))return undefined
  const roles={}
  for(const [name,value] of form){
    if(name.startsWith('targetRole-'))roles[name.slice('targetRole-'.length)]=roleOptions[Number(value)]
  }
  return roles
}
function readTargetDirectories(form,roles){
  if(!roles)return undefined
  const directories={}
  for(const [id,role] of Object.entries(roles)){
    if(role==='跳过')continue
    if(form.has('limit-'+id))directories[id]=form.getAll('directory-'+id)
  }
  return Object.keys(directories).length?directories:undefined
}
function invalidDirectories(node){
  return Object.entries(node.targetDirectories||{}).some(([id,paths])=>
    !paths.length||paths.some(path=>!projectConfig.bindings.some(b=>b.platform===id&&b.directory===path)))
}
function ruleOptions(values,selected){
  return Object.entries(values).map(([id,name])=>
    `<option value="${escapeHTML(id)}" ${id===selected?'selected':''}>${escapeHTML(name)}</option>`).join('')
}
function checkRule(label,i,selected,rule={}){
  return `<div class="check-rule">
      <input type="hidden" name="ruleName" value="${escapeHTML(label)}">
      <label class="check"><input type="checkbox" name="checks" value="${escapeHTML(label)}" ${selected?'checked':''}>${escapeHTML(checkName(label))}</label>
      <span class="rule-options">
        <select name="required${i}" aria-label="${escapeHTML(checkName(label))}${tr('是否必选')}">${ruleOptions({yes:tr('必选'),no:tr('可选')},rule.required===false?'no':'yes')}</select>
        <select name="evidence${i}" aria-label="${escapeHTML(checkName(label))}${tr('的证据')}">${ruleOptions(evidenceKinds,rule.evidence||'text')}</select>
      </span>
    </div>`
}
function customChecks(form){
  const input=form.elements.newCheck
  const add=()=>{
    const name=input.value.trim()
    if(!name)return input.focus()
    const list=form.querySelector('.rule-list')
    const choices=[...list.querySelectorAll('[name=checks]')]
    let item=choices.find(box=>box.value===name)
    if(!item){
      list.insertAdjacentHTML('beforeend',checkRule(name,choices.length,true))
      item=list.lastElementChild.querySelector('[name=checks]')
    }
    item.checked=true
    input.value=''
    item.dispatchEvent(new Event('input',{bubbles:true}))
    item.focus()
  }
  input.onkeydown=event=>{
    if(event.key==='Enter'&&!event.isComposing){event.preventDefault();add()}
  }
  form.querySelector('.add-check').onclick=add
  form.addEventListener('submit',()=>{if(input.value.trim())add()},true)
}
function nodeFields(n){
  const policy=n.acceptance||{}
  const choices=[...new Set([...n.checks,...projectConfig.checks,...checkLabels])]
  const reviewers=[...new Set(['Codex','Claude Code','Antigravity','Custom',...agents,policy.reviewer].filter(Boolean))]
  const rules=choices.map((name,i)=>checkRule(name,i,n.checks.includes(name),policy.rules?.[name]))
  const reviewerOptions=Object.fromEntries(reviewers.map(name=>[name,name==='Custom'?tr('自定义 Agent'):name]))
  const hint=projectConfig.skills.length?`${tr('继承项目组')}
`+projectConfig.skills.join('\n'):tr('留空继承项目组，每行一个名称或路径')
  return `<div class="two">
    ${field(tr('节点图标'),selectBox('icon',iconLabels,Object.keys(palette).indexOf(n.icon)))}
    ${field(tr('执行 Agent'),agentSelect(n.inheritAgent?'':n.agent,tr('按平台 · 默认 ')+(n.inheritAgent?n.agent:projectConfig.defaultAgent)))}
    </div>
    ${nodeTargetFields(n)}
    ${worktreeField(n.worktreeMode,true)}
    ${field(tr('Codex CLI · 隔离任务联网'),`<select name="taskNetwork">${ruleOptions({inherit:tr('继承项目组'),allow:tr('允许联网'),deny:tr('限制联网')},n.taskNetwork||'inherit')}</select>`)}
    <section class="acceptance-fields col">
      ${field(tr('验收方式'),`<select name="acceptanceMode">${ruleOptions(acceptanceModes,policy.mode||'basic')}</select>`)}
      <div class="two policy-options">
        <div class="reviewer-field">${field(tr('验收 Agent · 独立会话'),`<select name="reviewer">${ruleOptions(reviewerOptions,policy.reviewer||'Codex')}</select>`)}</div>
        ${field(tr('失败后自动返工'),selectBox('maxRepairs',[tr('关闭'),tr('最多 1 次'),tr('最多 2 次'),tr('最多 3 次'),tr('最多 4 次'),tr('最多 5 次')],policy.maxRepairs||0))}
      </div>
      <small class="auto-hint muted">${tr('全自动工作流中必选项通过后应用到本地。勾选「人工确认」时由你审批。')}</small>
      <h3>${tr('验收规则')}</h3>
      <div class="rule-list">${rules.join('')}</div>
      <div class="row"><input class="grow" type="text" name="newCheck" maxlength="1000" placeholder="${tr('自定义验收项')}" aria-label="${tr('自定义验收项')}">
        <button type="button" class="add-check link">${tr('添加')}</button></div>
    </section>
    ${field(tr('节点 Skill'),`<textarea name="nodeSkills" rows="2" placeholder="${escapeHTML(hint)}">${escapeHTML((n.skills||[]).join('\n'))}</textarea>`)}`
}
function readNodeFields(form,node){
  const agent=form.get('agent')
  const mode=form.get('acceptanceMode')
  const checks=form.getAll('checks')
  const skills=[...new Set(projectLines(form.get('nodeSkills')))]
  const targetRoles=readTargetRoles(form)
  const fields={name:form.get('name'),icon:Object.keys(palette)[+form.get('icon')],
    goal:form.get('goal').trim(),requirements:form.get('requirements'),materials:projectLines(form.get('materials')),
    taskNetwork:form.get('taskNetwork')||'inherit',
    worktreeMode:form.get('worktreeMode')||'inherit',
    checks,targetRoles,targetDirectories:readTargetDirectories(form,targetRoles),
    skills:skills.length?skills:undefined,inheritAgent:!agent,
    agent:agent||(node.inheritAgent?node.agent:projectConfig.defaultAgent),acceptance:undefined}
  if(mode!=='basic'){
    const choices=form.getAll('ruleName')
    const rules=Object.fromEntries(checks.map(name=>{
      const i=choices.indexOf(name)
      return [name,{required:form.get('required'+i)!=='no',evidence:form.get('evidence'+i)}]
    }))
    fields.acceptance={mode,rules,maxRepairs:+form.get('maxRepairs')}
    if(mode!=='manual')fields.acceptance.reviewer=form.get('reviewer')
  }
  return fields
}
function needsRequiredCheck(node){
  return node.acceptance&&node.checks.length&&node.checks.every(name=>node.acceptance.rules?.[name]?.required===false)
}
function editNode(){
  const n=currentNode()
  if(n.unconfigured)return locateNode(n.id)
  dialog(tr('编辑节点'),`
    ${field(tr('节点名称'),textInput('name',n.name,tr('例如，收藏交互')))}
    ${taskDefinitionFields(n)}
    ${nodeFields(n)}
    ${button('deleteNode',icon('Trash2',14)+tr('删除节点'),'danger')}
    `,tr('保存修改'),form=>{
      const fields=readNodeFields(form,n)
      if(!targets(fields).length)return fail(tr('请至少选择一个开发对象'))
      if(invalidDirectories(fields))return fail(tr('请为每个参与的开发对象选择有效的工程目录'))
      if(!fields.checks.length)return fail(tr('请至少选择一项验收规则'))
      if(needsRequiredCheck(fields))return fail(tr('请至少保留一个必选验收项'))
      fields.name=fields.name.trim()
      fields.targetRoles??={}
      fields.targetDirectories??={}
      fields.skills??=[]
      fields.acceptance??=false
      modifyWorkflow({UpdateNode:{node:n.id,fields}},()=>{
        focused=-1
        finish(tr('已保存节点'))
      })
    })
  customChecks(modal.querySelector('form'))
  modal.querySelector('.node-targets').oninput=()=>{ $('error').textContent='' }
}
function locateNode(id){
  modal.close()
  chooseNode(id)
  revealNode(id)
  const form=$('draftForm')
  if(form){
    const field=!form.elements.name.value.trim()?'name':'solution'
    form.elements[field].focus()
  }
}
function missingFields(n){
  const missing=[]
  if(!n.name.trim())missing.push(tr('节点名称'))
  if(!n.solution.trim())missing.push(tr('实现方案'))
  if(!targets(n).length)missing.push(tr('至少一个开发对象'))
  if(invalidDirectories(n))missing.push(tr('有效的工程目录'))
  if(!n.checks.length)missing.push(tr('至少一项验收规则'))
  if(needsRequiredCheck(n))missing.push(tr('至少一项必选验收规则'))
  return missing
}
function refreshDraft(n){
  const missing=missingFields(n)
  $('completeDraft').disabled=missing.length>0
  $('draftHint').textContent=missing.length?tr('还需补充')+missing.join(tr('、')):tr('确认后，节点将进入待执行状态')
  const el=frames.get(n.id).el
  el.querySelector('.desc .ell').textContent=n.solution.trim()||tr('待填写实现方案')
  refreshCardName(n)
}
function checkpointInput(input){
  if(editingField===input&&!input.matches('select,[type=checkbox]'))return
  checkpoint()
  editingField=input
  $('tools').querySelector('[data-do=undo]').disabled=false
  $('tools').querySelector('[data-do=redo]').disabled=true
}
function inspectDraft(n){
  const parents=active.edges.filter(([,to])=>to===n.id)
  const excluded=new Set([n.id,...parents.map(([id])=>id),...descendants(n.id).map(t=>t.id)])
  const choices=active.nodes.filter(t=>!excluded.has(t.id))
  const dependencies=parents.map(([id])=>`<div class="parent row">${icon('Workflow',14)}
    <span class="ell grow">${escapeHTML(nodeLabel(getNode(id)))}</span>
    ${actionIcon('unlink','X',tr('移除这条依赖'),id,14)}</div>`).join('')
  $('inspector').innerHTML=`<div class="inspect-head between">
    <div class="row"><span class="inspect-title">${tr('节点配置')}</span>${tag(tr('待配置'),'wait')}</div>
    ${actionIcon('hide','X',tr('关闭配置'))}</div>
    <form id="draftForm" autocomplete="off">
      <div class="scroll stack">
        <div class="draft-note row">${icon('CloudCheck',17)}<span>${tr('草稿自动保存，完成配置后才能执行。')}</span></div>
        ${field(tr('节点名称'),textInput('name',n.name,tr('例如，笔记列表排序')))}
        ${taskDefinitionFields(n)}
        ${field(tr('实现方案'),`<textarea name="solution" required maxlength="72" placeholder="${tr('例如，置顶笔记优先，其余按最近编辑时间排序')}">${escapeHTML(n.solution)}</textarea>`)}
        <div class="col"><h3>${tr('上游节点')}</h3>${dependencies}
          ${!parents.length&&!choices.length?`<span class="muted small">${tr('独立节点')}</span>`:''}
          ${choices.length?`<select name="after" aria-label="${tr('添加上游节点')}">
            <option value="">${parents.length?tr('添加上游节点'):tr('独立节点，可选择上游')}</option>
            ${choices.map(t=>`<option value="${t.id}">${escapeHTML(nodeLabel(t))}</option>`).join('')}</select>`:''}
        </div>
        ${nodeFields(n)}
      </div>
      <footer><div id="draftHint" role="status"></div>
        <div class="row">
          ${actionIcon('deleteNode','Trash2',tr('删除节点'))}
          <button type="submit" id="completeDraft" class="btn solid grow">${icon('Check',15)}${tr('完成配置')}</button>
        </div>
      </footer>
    </form>`
  const form=$('draftForm')
  customChecks(form)
  refreshDraft(n)
  form.addEventListener('input',event=>{
    const input=event.target
    if(input.name==='after'||input.name==='newCheck')return
    checkpointInput(input)
    const fields=new FormData(form)
    Object.assign(n,readNodeFields(fields,n),{solution:fields.get('solution')})
    if(n.worktreeMode==='inherit')delete n.worktreeMode
    if(input.closest('.node-targets'))draw()
    if(input.name==='icon')frames.get(n.id).el.querySelector('.badge').outerHTML=badge(n)
    refreshDraft(n)
    if(input.name==='name')syncComposer()
    save()
  })
  form.addEventListener('focusout',()=>{editingField=null})
  form.elements.after?.addEventListener('change',event=>connect(event.target.value,n.id))
  form.addEventListener('submit',event=>{
    event.preventDefault()
    if(missingFields(n).length)return
    const fields={name:n.name.trim(),solution:n.solution.trim()}
    modifyWorkflow({UpdateNode:{node:n.id,fields}},()=>finish(tr('已完成配置，节点待执行')))
  })
}
function removeNodes(){
  const items=selection()
  if(!items.length)return
  const child=data.flows.find(flow=>flow.parent?.workflow===active.id&&items.some(n=>flow.parent.node===n.id))
  if(child)return dialog(tr('节点包含子工作流'),`<p>${tr('请先进入「')}${escapeHTML(child.name)}${tr('」，从顶部工作流菜单处理子工作流。')}</p>
    ${button('enterSubflow',tr('进入子工作流'),'btn solid',child.id)}`)
  const label=items.length===1?'「'+nodeLabel(items[0])+tr('」'):tr('选中的 ')+items.length+tr(' 个节点')
  dialog(tr('删除节点'),`<p>${tr('移除')}${escapeHTML(label)}${tr('及其连线和方案。可以使用撤销恢复。')}</p>`,tr('删除节点'),()=>{
    modifyWorkflow({DeleteNodes:items.map(node=>node.id)},()=>{
      for(const node of items)expandedPlans.delete(node.id)
      selected=active.nodes[0]?.id??null;focused=-1;tab=0;multi.clear()
      finish(tr('已删除节点'),true)
    })
  })
}

function impact(n){
  const items=descendants(n.id)
  return `<div class="col"><h3>${tr('下游影响 ·')} ${items.length} ${tr('个节点')}</h3>
    ${items.map(item=>`<div class="between box"><span class="row">${badge(item)}${ell(nodeLabel(item))}</span>${tag(item.unconfigured?tr('待配置'):tr('建议复验'),'wait')}</div>`).join('')||`<span class="note">${tr('当前节点没有下游依赖。')}</span>`}
    <p class="note">${tr('按画布依赖关系估算。方案切换时，已完成的下游节点会加入复验列表。')}</p></div>`
}
function activate(index){
  const n=currentNode(),p=n.plans[index]
  if(p.unconfigured)return openPlanDraft(n,index)
  if(p.abandoned)return
  if(p.draft)return runCandidate(n,index)
  if(waitForConfiguration(n))return
  const affected=scope(n).filter(i=>p.targets.includes(i)&&n.live[i]!==index&&!p.pendingTargets?.includes(i))
  if(!affected.length)return toast(tr('该方案没有可切换的目标平台'))
  const managed=affected.some(i=>projectConfig.bindings?.some(b=>b.repository&&(b.platform===platformIds()[i]||b.platform==='shared'&&(!n.targetRoles||n.targetRoles.shared==='开发')))||
    flowRuns(n).some(r=>r.platform===platformIds()[i]&&r.status==='accepted'&&r.result?.git))
  if(managed){
    if(affected.length===1)return rollbackGit(n,index,affected[0])
    return dialog(tr('选择回退平台'),affected.map(i=>`<label class="check"><input type="radio" name="platform" required value="${i}">${platformName(i)}</label>`).join(''),
      tr('预览回退'),form=>rollbackGit(n,index,Number(form.get('platform'))))
  }
  const label=tr('回退到方案 ')+planLetter(n,index)+tr(' · 画布演示')
  dialog(label,`<div class="box col"><h3>${escapeHTML(n.name)} · ${escapeHTML(p.title)}</h3>
    ${affected.map(i=>`<div class="between small">${platformName(i)}<span>${tr('方案')} ${planLetter(n,n.live[i])}　${tr('→　方案')} ${planLetter(n,index)}</span></div>`).join('')}</div>
    ${impact(n)}
    ${field(tr('决策记录'),`<textarea name="note" maxlength="1000" placeholder="${tr('可选，记录选择此方案的原因')}"></textarea>`)}
    <p class="note">${tr('仅模拟画布和存档回退。工程代码需另行恢复。')}</p>`,
    tr('确认回退'),form=>{
      checkpoint()
      const old=affected.map(i=>platformName(i)+' '+planLetter(n,n.live[i])+' → '+planLetter(n,index)).join(tr('，'))
      for(const i of affected){
        n.plans[n.live[i]].agent??=n.agent
        n.live[i]=index;n.states[i]='done'
        if(n.acceptedRuns)delete n.acceptedRuns[platformIds()[i]]
        verifyDescendants(n,i)
      }
      if(p.agent)n.agent=p.agent
      p.draft=false
      const reason=form.get('note').trim()||tr('原因待补充')
      record(`${n.name} ${tr('· 模拟回退')}`,`${old}\n${reason}`,n,n.agent,'simulation')
      focused=-1;tab=0
      finish(tr('方案 {0} 已在{1}生效',planLetter(n,index),platformLabel(affected)),!expandedPlans.has(n.id))
      revealNode(n.id)
    })
}
function verifyDescendants(node,index){
  const pending=[[node,index]]
  const seen=new Set()
  while(pending.length){
    const [parent,source]=pending.pop()
    const key=parent.id+'@'+source
    if(seen.has(key))continue
    seen.add(key)
    for(const [from,to] of active.edges){
      if(from!==parent.id)continue
      const child=getNode(to)
      for(const i of targets(child)){
        if(i!==source&&nodeRole(parent,i)==='开发')continue
        if(child.states[i]==='done')child.states[i]='verify'
        pending.push([child,i])
      }
    }
  }
}
function dropPlan(i){
  const n=currentNode(),p=n.plans[i]
  if(p.unconfigured)return openPlanDraft(n,i)
  dialog(tr('放弃候选方案'),`<p>${tr('将')} ${escapeHTML(p.title)} ${tr('归档为废案。')}</p>`,tr('归档'),()=>{
    checkpoint()
    p.draft=false;p.abandoned=true;focused=-1
    record(tr('放弃方案 ')+planLetter(n,i),p.description,n)
    finish(tr('已归档为废案'),!expandedPlans.has(n.id))
    revealNode(n.id)
  })
}
function compare(){
  const n=currentNode()
  const columns=visiblePlans(n).filter(entry=>!entry.plan.unconfigured).map(({plan:p,index:i,platforms,live,label,available})=>`<div class="box col">
    <div class="between"><b>${tr('方案')} ${planLetter(n,i)}</b>${tag(label,live?'good':p.draft?'wait':'')}</div>
    <h3>${escapeHTML(p.title)}</h3>
    ${planPreview(n,i)}<p>${escapeHTML(p.description)}</p>
    ${p.note?`<p>${tr('备注')}　${escapeHTML(p.note)}</p>`:''}
    <small class="muted">${platformLabel(platforms)}</small>
    ${button('codeVersion',icon('Code2')+tr('查看代码'),'btn',String(i))}
    ${candidatePlatforms(n,p).length?button('runCandidate',tr('执行候选方案'),'btn',String(i)):!p.abandoned&&available.length?button('rollback',tr('回退到此版'),'btn',String(i)):''}</div>`).join('')
  dialog(tr('方案对比 · ')+n.name,`<div class="two">${columns}</div><p class="note">${tr('回退范围取决于画布选中的开发平台。')}</p>`, '',null,true)
}
function configurationStatus(){
  const drafts=active.nodes.filter(n=>n.unconfigured)
  const blocked=new Set(drafts.map(n=>n.id))
  // A completed intermediate node cannot bypass an unconfigured ancestor.
  for(const id of blocked){
    for(const [from,to] of active.edges)if(from===id)blocked.add(to)
  }
  const count=blocked.size-drafts.length
  const summary=`${drafts.length} ${tr('个节点待配置')}`+(count?`，${count} ${tr('个下游节点等待中')}`:'')
  const notice=drafts.length?`<div class="box between"><span class="small">${summary}</span>
    ${button('locate',tr('去配置'),'link',drafts[0].id)}</div>`:''
  return {blocked,notice,summary}
}
function waitForConfiguration(n){
  if(!configurationStatus().blocked.has(n.id))return false
  const draft=active.nodes.find(t=>t.unconfigured&&(t===n||descendants(t.id).includes(n)))
  dialog(tr('等待节点配置'),`<p>${tr('请先完成「')}${escapeHTML(nodeLabel(draft))}${tr('」的配置。')}</p>
    ${button('locate',tr('去配置'),'btn solid',draft.id)}`)
  return true
}
function snapshots(){
  if(!active)return
  dialog(tr('工作流快照'),`${field(tr('快照名称'),textInput('name','',active.name+' · '+stamp()).replace('required',''))}
    ${active.snapshots.map(s=>`<div class="box between"><div class="grow"><h3 class="ell">${escapeHTML(s.name)}</h3><span class="note">${escapeHTML(s.time)} · ${s.body.nodes.length} ${tr('个节点')}</span></div>${button('restore',tr('恢复'),'btn',s.id)}</div>`).join('')||`<p class="note">${tr('保存当前画布、节点方案、平台状态和执行记录。恢复前将自动备份当前工作流。')}</p>`}`,
    tr('保存快照'),form=>{
      const name=form.get('name').trim()||active.name+' · '+stamp()
      applyEdit({Snapshot:{workflow:active.id,name}},()=>finish(tr('快照已保存')))
    })
}
function restore(id){
  const snap=active.snapshots.find(s=>s.id===id)
  const conflict=flowNameTaken(snap.body.name,active.id)
  const hierarchy=snap.subflows?.length||data.flows.some(flow=>flow.parent?.workflow===active.id)
  dialog(tr('恢复工作流'),`<p>${tr('恢复「')}${escapeHTML(snap.name)}${tr('」中的')} ${snap.body.nodes.length} ${tr('个节点。当前工作流会先保存为快照。')}</p>
    ${hierarchy?`<p class="note">${tr('一并恢复')} `+(snap.subflows?.length||0)+` ${tr('个子工作流，之后新增的分支会单独归档。')}</p>`:''}
    ${conflict?`<p class="note">${tr('快照中的名称已被占用，将沿用当前工作流名称。')}</p>`:''}`,tr('备份并恢复'),()=>{
    applyEdit({RestoreSnapshot:{workflow:active.id,snapshot:id}},()=>{
      multi.clear()
      selected=active.nodes[0]?.id??null;focused=-1;platform=-1;tab=0
      if(hierarchy){undoStack=[];redoStack=[]}
      finish(tr('工作流已恢复'),true)
    },!hierarchy)
  })
}
async function exportFile(name,contents){
  try{
    if(await services.exportFile({name,contents})){
      modal.close()
      toast(tr('已导出 ')+name)
    }
  }catch(error){
    if(modal.open)fail(String(error))
    else toast(String(error))
  }
}
async function handoff(){
  const n=currentNode()
  if(waitForConfiguration(n))return
  const notes=[`# ${active.name} · ${n.name}`,`${tr('项目组')} ${data.project} · ${categoryName(flowCategory(active))} · ${modes[active.mode]}`,
    ...(splitRule(active)?[tr('任务划分规则')+' '+splitRule(active)]:[]),
    `${tr('任务目标')} ${n.goal||n.name}`,...(n.requirements?[n.requirements]:[]),
    ...(n.materials||[]).map(item=>tr('参考资料 ')+item),
    `${tr('执行 Agent')} ${n.agent}`,`${tr('验收项')} ${n.checks.map(checkName).join(tr('、'))}`,...indices(active.roles).filter(i=>nodeRole(n,i)!=='跳过').map(i=>{
      const state=nodeRole(n,i)==='开发'?labelState[displayState(n,i)]:tr('仅参考')
      return `${platformName(i)} · ${state} ${tr('· 方案')} ${planLetter(n,n.live[i])}`
    }),
    ...Object.entries(n.targetDirectories||{}).map(([id,paths])=>targetName(id)+' · '+paths.join(tr('、'))),
    ...n.plans.flatMap((p,i)=>p.unconfigured?[]:[`${tr('## 方案')} ${planLetter(n,i)}  ${p.title}\n\n${p.description}`+(p.note?`

${tr('备注')}　`+p.note:'')]),
    tr('## 决策记录'),...n.history.map(h=>`${h.time} ${h.label}\n\n${h.note}`),tr('此记录来自 DevFlow，本地模拟执行结果仅供参考。')]
  for(const run of flowRuns(n)){
    notes.push(`## ${runPlatform(run)} · ${run.planTitle} · ${runLabel(run)}`,
      `${tr('运行 ID')} ${run.run} · ${run.agent||run.execution?.agent||run.preferredAgent} · ${run.source} ${run.revision}`)
    for(const report of [run.handoff,run.result])if(report)notes.push(JSON.stringify(report,null,2))
  }
  const links=n.plans.flatMap((p,i)=>p.unconfigured?[]:(p.codeLinks||[]).map(link=>({link,version:planLetter(n,i)})))
  if(links.length&&codeBridge){
    notes.push(tr('## 本机代码关联'))
    for(const {link,version} of links){
      const title=`${tr('方案')} ${version} · ${platformName(link.platform)} · ${link.name}`
      try{
        const info=await codeBridge.postMessage({action:'details',id:link.id})
        const changes=changeBlocks(link,info).map(b=>b.label+(b.before?'（'+b.before+'）':''))
        notes.push(`${title}\n\n${tr('当前代码')} ${info.current}\n\n${tr('只读快照')} ${info.snapshot}`)
        if(changes.length)notes.push(tr('关键改动（')+(link.marks?tr('手动标注'):tr(info.base))+'） · '+changes.join(tr('、')))
      }catch{notes.push(title+tr(' · 当前设备需要重新关联'))}
    }
  }
  exportFile(n.name+tr('-交接.md'),notes.join('\n\n'))
}
function readWorkflowGraph(raw){
  if(raw.version!==1||!Array.isArray(raw.nodes)||raw.nodes.length>300||![0,1].includes(raw.type))throw Error()
  const string=(v,length=1000)=>String(v||'').slice(0,length)
  const history=items=>Array.isArray(items)?items.map(h=>({
    label:string(h.label),note:string(h.note,6000),time:string(h.time,80)
  })):[]
  const platforms=raw.platforms===undefined?[...legacyPlatforms]:raw.platforms
  if(!Array.isArray(platforms)||!platforms.every(validPlatform)||new Set(platforms).size!==platforms.length||
    !Array.isArray(raw.roles)||raw.roles.length!==platforms.length||!raw.roles.includes('开发')||!raw.roles.every(r=>roleOptions.includes(r)))throw Error()
  const positions=indices(platforms)
  const importedTargets=values=>positions.filter(i=>Array.isArray(values)&&values.includes(i))
  const groupIds=new Map()
  const nodes=raw.nodes.map((s,i)=>{
    const t=s.unconfigured===true?blankTask(platforms):task(string(s.name,72)||tr('节点 ')+(i+1),'Box',tr('默认方案'),platforms)
    if(Object.hasOwn(palette,s.icon))t.icon=s.icon
    if(typeof s.group==='string'&&s.group){
      if(!groupIds.has(s.group))groupIds.set(s.group,uid())
      t.group=groupIds.get(s.group)
    }
    t.x=Number.isFinite(s.x)?s.x:0;t.y=Number.isFinite(s.y)?s.y:0
    Object.assign(t,cardSize(s,false),cardSize(s,true))
    if(agents.includes(s.agent))t.agent=s.agent
    if(['isolated','shared'].includes(s.worktreeMode))t.worktreeMode=s.worktreeMode
    t.checks=s.checks.map(c=>string(c,1000))
    for(const key of ['goal','requirements']){
      if(s[key]==null)continue
      if(typeof s[key]!=='string')throw Error()
      t[key]=s[key]
    }
    if(s.materials!=null){
      if(!Array.isArray(s.materials)||s.materials.some(v=>typeof v!=='string'||!v.trim()))throw Error()
      t.materials=[...s.materials]
    }
    if(s.targetRoles!=null){
      const roles=s.targetRoles
      if(typeof roles!=='object'||Array.isArray(roles)||Object.entries(roles).some(([id,role])=>
        (id!=='shared'&&!platforms.includes(id))||!roleOptions.includes(role))||
        !t.unconfigured&&!platforms.some(id=>roles[id]==='开发'))throw Error()
      t.targetRoles={...roles}
    }
    if(s.targetDirectories!=null){
      const dirs=s.targetDirectories
      if(typeof dirs!=='object'||Array.isArray(dirs)||Object.entries(dirs).some(([id,paths])=>
        !Object.hasOwn(t.targetRoles||{},id)||!Array.isArray(paths)||(!t.unconfigured&&!paths.length)||
        new Set(paths).size!==paths.length||paths.some(path=>typeof path!=='string'||!path.trim())))throw Error()
      t.targetDirectories=copy(dirs)
    }
    if(Array.isArray(s.skills))t.skills=s.skills.map(name=>string(name).trim()).filter(Boolean)
    if(s.acceptance){
      const {mode,reviewer,maxRepairs=0,rules={}}=s.acceptance
      if(!['manual','agent','auto'].includes(mode)||!Number.isInteger(maxRepairs)||maxRepairs<0||maxRepairs>5)throw Error()
      t.acceptance={mode,maxRepairs,rules:Object.fromEntries(t.checks.map(name=>{
        const rule=rules[name]||{}
        const evidence=rule.evidence||'text'
        if(!Object.hasOwn(evidenceKinds,evidence))throw Error()
        return [name,{evidence,required:rule.required!==false}]
      }))}
      if(mode!=='manual'){
        if(typeof reviewer!=='string'||!reviewer.trim()||/[<>@\x00-\x1f]/.test(reviewer))throw Error()
        t.acceptance.reviewer=reviewer
      }
      if(new Set(t.checks).size!==t.checks.length||(!t.unconfigured&&needsRequiredCheck(t)))throw Error()
    }
    t.history=history(s.history)
    if(t.unconfigured){
      t.name=string(s.name,72)
      t.solution=string(s.solution,72)
      return t
    }
    if(s.live?.length!==platforms.length||s.states?.length!==platforms.length)throw Error()
    t.plans=s.plans.map((p,index)=>({
      ...makePlan(string(p.title,72),string(p.description,1500),platforms),
      note:string(p.note,1000),
      targets:importedTargets(p.targets),draft:!!p.draft||!!p.unconfigured,abandoned:!!p.abandoned,
      pendingTargets:importedTargets(p.pendingTargets).filter(i=>p.targets.includes(i)&&s.live[i]!==index),
      unconfigured:!!p.unconfigured,
      version:Number.isSafeInteger(p.version)&&p.version>=index?p.version:index,
      base:Number.isInteger(p.base)&&p.base>=0&&p.base<index?p.base:undefined,
      screenshot:validPlanImage(p.screenshot)?p.screenshot:undefined,
      diagram:p.diagram,
      codeLinks:importedCodeLinks(p.codeLinks,platforms.length),
      x:Number.isFinite(p.x)?p.x:0,y:Number.isFinite(p.y)?p.y:0,
      agent:agents.includes(p.agent)?p.agent:t.agent
    }))
    t.live=positions.map(i=>{
      const plan=t.plans[s.live[i]]
      if(!Number.isInteger(s.live[i])||!plan||plan.draft||!plan.targets.includes(i))throw Error()
      return s.live[i]
    })
    t.states=positions.map(i=>['done','verify','wip','ready'].includes(s.states[i])?s.states[i]:'ready')
    return t
  })
  const ids=raw.nodes.map(n=>n.id)
  clearSingletonGroups(nodes)
  const links=raw.edges.map(([a,b])=>[ids.indexOf(a),ids.indexOf(b)])
  const f=workflow(suggestFlowName(string(raw.name,72).trim(),tr(' · 导入')),raw.type,nodes,links)
  if(!levels(f))throw Error()
  const category=flowCategory(raw)
  f.categoryId=category.id
  const rule=raw.splitRule??(raw.categoryRule!==category.rule?raw.categoryRule:null)
  if(rule!=null){
    if(typeof rule!=='string'||rule.length>4000)throw Error()
    if(rule.trim())f.splitRule=rule.trim()
  }
  f.platforms=platforms
  f.roles=raw.roles
  f.mode=modes[raw.mode]?Number(raw.mode):1
  if(raw.enhancement==='swarm')f.enhancement='swarm'
  if(['isolated','shared'].includes(raw.worktreeMode))f.worktreeMode=raw.worktreeMode
  if(raw.sourcePolicy!=null){
    if(!Object.hasOwn(sourcePolicies,raw.sourcePolicy))throw Error()
    f.sourcePolicy=raw.sourcePolicy
  }
  for(const key of swarmLimits){
    if(raw[key]==null)continue
    if(!Number.isInteger(raw[key])||raw[key]<1||raw[key]>255)throw Error()
    f[key]=raw[key]
  }
  f.history=history(raw.history)
  f.arranged=true
  if(Number.isInteger(raw.maxSubflowDepth)&&raw.maxSubflowDepth>=1&&raw.maxSubflowDepth<=10)f.maxSubflowDepth=raw.maxSubflowDepth
  return f
}
function importWorkflow(text){
  const raw=JSON.parse(text)
  const f=readWorkflowGraph(raw)
  const imported=[f]
  const graphs=new Map([[raw.id,{source:raw,flow:f,depth:0}]])
  for(const source of raw.subflows??[]){
    const owner=graphs.get(source.parent?.workflow)
    if(!owner||!source.id||graphs.has(source.id)||owner.depth>=(f.maxSubflowDepth??3))throw Error()
    const position=owner.source.nodes.findIndex(node=>node.id===source.parent.node)
    const index=owner.source.nodes[position]?.plans.findIndex(plan=>plan.id===source.parent.plan)
    const node=owner.flow.nodes[position]
    const plan=node?.plans[index]
    if(!plan||plan.unconfigured||imported.some(child=>child.parent?.plan===plan.id))throw Error()
    const flow=readWorkflowGraph(source)
    flow.name=String(source.name||tr('子工作流')).trim().slice(0,72)||tr('子工作流')
    flow.parent={workflow:owner.flow.id,node:node.id,plan:plan.id}
    delete flow.maxSubflowDepth
    imported.push(flow)
    graphs.set(source.id,{source,flow,depth:owner.depth+1})
  }
  locked(async()=>{
    const flows=[...data.flows,...imported]
    const project={...data,flows,current:f.id,selection:f.nodes[0]?.id??null,focused:-1,focusedPlan:null}
    if(!await persist(project))throw storage.error
    data.flows=flows
    switchFlow(f)
    toast(tr('已导入工作流'))
  })
}
$('loadFile').onchange=async event=>{
  try{
    const file=event.target.files[0]
    if(!file)return
    if(file.size>20000000)throw Error()
    importWorkflow(await file.text())
  }catch{toast(tr('请使用 DevFlow 导出的工作流 JSON 文件'))}
  finally{event.target.value=''}
}
function menu(){
  const options=[['settings','Settings2',tr('名称、平台与执行模式')],['publish','CloudCheck',tr('发布本地版本')],['export','Download',tr('导出工作流 JSON')],['import','Upload',tr('导入工作流 JSON')],['snap','Camera',tr('管理快照')]]
  options.push(active.parent?['deleteFlow','Trash2',tr('删除此子工作流')]:['archive','Archive',tr('归档工作流')])
  const {blocked,notice}=configurationStatus()
  const version=active.published
  const matches=active.snapshots.filter(s=>s.name==='发布 v'+version&&s.body.published===version)
  const status=!version?tr('草稿'):matches.length===1?tr('已发布 v')+version:tr('历史编号 v')+version+tr(' · 缺少唯一发布快照')
  dialog(active.name,`<div class="between">${tag(categoryName(flowCategory(active)))}${tag(status,'on')}</div>
    ${notice}${blocked.size?`<p class="note">${tr('发布时仅包含已配置且上游配置完整的节点。导出 JSON 和保存快照会保留全部草稿。')}</p>`:''}
    <div class="col">${options.map(([a,i,label])=>button(a,icon(i)+label,'item')).join('')}</div>`)
}
function publish(){
  if(!active.nodes.length)return fail(tr('请先添加任务再发布工作流'))
  const {blocked,notice}=configurationStatus()
  if(blocked.size===active.nodes.length)return dialog(tr('等待节点配置'),notice)
  locked(async()=>{
    const result=await services.publishWorkflow({id:active.id,revision:storage.revision})
    if(!await refreshProject(result))return
    finish(tr('本地版本 v')+active.published+tr(' 已发布'))
  })
}
function memory(){
  const entries=data.flows.flatMap(f=>f.nodes.flatMap(n=>n.history.filter(h=>/方案|回退|plan|roll back/i.test(h.label)).map(h=>({...h,label:n.name+' · '+h.label}))))
  dialog(tr('项目知识库'),`<div class="note">${escapeHTML(data.project)} ${tr('· 项目约定与方案决策')}</div>
    ${field(tr('补充项目约定'),`<textarea name="note" maxlength="1000" required placeholder="${tr('输入希望保留的项目经验')}"></textarea>`)}
    <div>${eventList([...data.memory,...entries])}</div>`,tr('保存约定'),form=>{
      data.memory.unshift({label:tr('项目约定'),note:form.get('note').trim(),time:stamp()})
      finish(tr('已加入项目知识库'))
    })
}
function handle(action,id,context=null){
  const n=context?.node??currentNode(),i=Number(id)
  switch(action){
    case 'create':setup(true,id);break
    case 'newCategory':editCategory();break
    case 'editCategory':editCategory(id);break
    case 'deleteCategory':deleteCategory(id);break
    case 'settings':setup(false);break
    case 'sidebar':
      clearTimeout(sidebarCloseTimer)
      if(narrow())app.classList.toggle('reveal')
      else hiddenSide=!hiddenSide
      updatePanels();save();break
    case 'collapse':
    case 'toggleFlowTree':{
      clearTimeout(sidebarCloseTimer)
      const toggled=action==='collapse'?collapsed:expandedWorkflows
      if(toggled.has(id))toggled.delete(id)
      else toggled.add(id)
      renderSidebar(flowPath(active))
      $('sidebar').querySelector(`[data-do="${action}"][data-id="${CSS.escape(id)}"]`)?.focus({preventScroll:true})
      save()
      break
    }
    case 'openFlow':switchFlow(data.flows.find(f=>f.id===id),true);break
    case 'ancestor':returnToFlow(id);break
    case 'newSubflow':createSubflow(n,i);break
    case 'enterSubflow':modal.close();enterSubflow(id);break
    case 'childTask':enterSubflow(...JSON.parse(id));break
    case 'toggleSubflow':{
      const fitted=isFitted()
      if(expandedSubflows.has(id))expandedSubflows.delete(id)
      else expandedSubflows.add(id)
      draw()
      if(fitted)fit()
      else revealNode(data.flows.find(flow=>flow.id===id)?.parent?.node)
      break
    }
    case 'renameFlow':renameFlow(id);break
    case 'deleteFlow':deleteFlow(id||active?.id);break
    case 'archive':archiveFlow(id||active?.id);break
    case 'archives':showArchives();break
    case 'unarchive':restoreArchive(id);break
    case 'project':showProjectGroups(false,context?.trigger);break
    case 'groupArchives':showProjectGroups(true);break
    case 'newGroup':editProjectGroup();break
    case 'editGroup':editProjectGroup(id);break
    case 'worktreeStorage':showWorktreeStorage();break
    case 'switchGroup':if(id!==data.groupId)changeProject({action:'switch',id});break
    case 'flowOptions':menu();break
    case 'swarmPanel':showSwarm();break
    case 'swarmControl':controlSwarm(id);break
    case 'swarmDetails':openSwarmRun(id);break
    case 'swarmRetry':case 'swarmUnblock':recoverSwarmTask(id,action==='swarmRetry');break
    case 'swarmRespond':respondSwarm(id);break
    case 'swarmWake':updateSwarm(()=>services.retryCoordination({project:data.groupId,workflow:id}));break
    case 'swarmFlow':modal.close();switchFlow(data.flows.find(f=>f.id===id));break
    case 'history':dialog(tr('运行记录 · ')+active.name,`<div id="run-history">${runHistory()}</div>`);break
    case 'assistanceList':showAssistance();break
    case 'assistDecision':confirmAssistance(...JSON.parse(id));break
    case 'runFailures':showFailures();break
    case 'failureDetails':openSwarmRun(id);break
    case 'retryFailed':retryFailed(id);break
    case 'copyFailure':copyFailure(id);break
    case 'notifyReview':notifyReview(id);break
    case 'memory':memory();break
    case 'run':showRun();break
    case 'runCandidate':runCandidate(n,i);break
    case 'redeliver':
    case 'openDelivery':
    case 'cancelDelivery':
    case 'copyDelivery':handleDelivery(action,id);break
    case 'copyRun':copyRun(id);break
    case 'copyDelegation':copyDelegation(id);break
    case 'copyContext':copyRun(id,true);break
    case 'copyResume':copyAgentText(tr('续接命令'),id);break
    case 'copySessionId':copyAgentText(tr('会话 ID'),id);break
    case 'openCodex':openRunSession(id,'codex');break
    case 'openAntigravity':openRunSession(id,'antigravity');break
    case 'resumeSession':openRunSession(id,'resume');break
    case 'openClaude':openClaude(id);break
    case 'delegateRun':delegateRun(runCache.get(id));break
    case 'takeTask':locked(()=>takeTask(runCache.get(id)));break
    case 'deliverTask':locked(()=>openDelivery(runCache.get(id)));break
    case 'transferTask':transferTask(runCache.get(id));break
    case 'renewTask':locked(()=>renewTask(runCache.get(id)));break
    case 'linkDelivery':linkDelivery(runCache.get(id));break
    case 'runDetails':runDetails(runCache.get(id));break
    case 'restoreWorktree':locked(()=>restoreWorktree(id));break
    case 'gitCommit':showGitCommit(id);break
    case 'cancelRun':cancelRun(runCache.get(id));break
    case 'acceptRun':case 'rejectRun':decideRun(runCache.get(id),action==='acceptRun');break
    case 'runNode':case 'reviewNode':showNodeRun(id,action==='reviewNode',context?.work);break
    case 'snap':snapshots();break
    case 'restore':restore(id);break
    case 'storageError':showSaveError();break
    case 'backupProject':exportFile(tr('DevFlow-工程备份.json'),storedProject(data,true));break
    case 'publish':publish();break
    case 'export':exportFile(active.name+'.json',JSON.stringify(exportWorkflowTree(),null,2));break
    case 'import':modal.close();$('loadFile').click();break
    case 'handoff':handoff();break
    case 'undo':goBack(undoStack,redoStack);break
    case 'redo':goBack(redoStack,undoStack);break
    case 'platform':filterPlatform(i);break
    case 'add':addBlank();break
    case 'append':addBlank(null,id);break
    case 'locate':locateNode(id);break
    case 'configure':editNode();break
    case 'unlink':modifyWorkflow({Disconnect:[id,n.id]},()=>render());break
    case 'deleteNode':removeNodes();break
    case 'hide':case 'info':
      hiddenInfo=action==='hide'||!hiddenInfo
      updatePanels()
      if(!hiddenInfo&&!isFitted())revealNode(selected)
      save();break
    case 'tab':tab=i;inspect();save();break
    case 'parallel':addPlan();break
    case 'togglePlans':togglePlans(id);break
    case 'editPlan':openPlanDraft(n,i);break
    case 'editPlanInfo':editPlanInfo(n,i);break
    case 'rerunPlan':rerunPlan(n,i);break
    case 'deletePlanDraft':removePlanDraft();break
    case 'removeFigure':removeFigure(n,i);break
    case 'viewFigure':viewPlanFigure(n,i);break
    case 'rollback':case 'activate':activate(i);break
    case 'drop':dropPlan(i);break
    case 'impact':dialog(tr('影响范围 · ')+n.name,impact(n));break
    case 'compare':if(!modal.open)compare();break
    case 'codeVersion':modal.close();focused=i===shownIndex(n)?-1:i;tab=1;inspect();draw();save();break
    case 'bindCode':case 'unlinkCode':case 'codePaths':case 'markLines':case 'refreshCode':
    case 'openSource':case 'openSnapshot':case 'revealSource':case 'revealSnapshot':
      codeAction(action,id);break
    case 'select':case 'hand':case 'box':tool=action;render();break
    case 'map':mapPreference=!mapVisible();shell();applyView();save();break
    case 'insert':addBlank(null,...active.edges[i]);break
    case 'rename':renameNode(selected);break
    case 'fitTitle':fitCardTitle(n);break
    case 'resetSize':setCardSize(n,{});break
    case 'commands':showCommands();break
    case 'duplicate':duplicateNodes();break
    case 'group':case 'ungroup':groupNodes(action==='group');break
    case 'removeSelection':removeNodes();break
    case 'single':chooseNode(id);break
    case 'selectGroup':selectNodes(active.nodes.filter(t=>t.group===id).map(t=>t.id));break
    case 'commandResult':executeCommand(i);break
    case 'minus':zoom(.85);break
    case 'plus':zoom(1.15);break
    case 'actual':zoom(1/view.k);break
    case 'fit':fit();break
    case 'layout':checkpoint();layout(active);render(true);break
    case 'focusPrompt':focusPrompt();break
    case 'edge':{
      const [from,to]=active.edges[i]
      dialog(tr('编辑依赖关系'),`<p>${escapeHTML(nodeLabel(getNode(from)))} → ${escapeHTML(nodeLabel(getNode(to)))}</p>`,tr('移除此连线'),()=>{
        modifyWorkflow({Disconnect:[from,to]},()=>finish(tr('连线已移除')))
      });break
    }
    case 'close':modal.close();break
  }
}
const canvasMenu=$('canvasMenu')
let menuContext=null
function hideCanvasMenu(){
  menuContext?.entry?.removeAttribute('aria-expanded')
  canvasMenu.hidden=true
  canvasMenu.replaceChildren()
  menuContext=null
}
function showMenu(event,items,label){
  canvasMenu.setAttribute('aria-label',label)
  canvasMenu.innerHTML=items.join('')
  canvasMenu.hidden=false
  const buttons=canvasMenu.querySelectorAll('button')
  buttons.forEach(el=>el.setAttribute('role','menuitem'))
  canvasMenu.style.left=Math.max(6,Math.min(event.clientX,innerWidth-canvasMenu.offsetWidth-6))+'px'
  canvasMenu.style.top=Math.max(6,Math.min(event.clientY,innerHeight-canvasMenu.offsetHeight-6))+'px'
  buttons[0].focus({preventScroll:true})
}
$('sidebar').addEventListener('contextmenu',event=>{
  const group=event.target.closest('.group')?.querySelector('[data-do="editCategory"]')
  if(group){
    event.preventDefault()
    const id=group.dataset.id
    hideCanvasMenu()
    return showMenu(event,[
      button('editCategory',icon('Settings2')+tr('编辑组别'),'',id),
      button('deleteCategory',icon('Trash2')+tr('删除组别'),'danger',id)
    ],tr('工作流组别'))
  }
  const entry=event.target.closest('.flow-entry')?.querySelector('[data-do="openFlow"]')
  if(!entry)return
  event.preventDefault()
  clearTimeout(sidebarCloseTimer)
  hideCanvasMenu()
  hideWireInsert()
  menuContext={entry}
  entry.setAttribute('aria-expanded','true')
  const id=entry.dataset.id
  showMenu(event,[
    button('renameFlow',icon('FilePenLine')+tr('重命名'),'',id),
    data.flows.find(flow=>flow.id===id)?.parent?'':button('archive',icon('Archive')+tr('归档'),'',id),
    '<hr>',button('deleteFlow',icon('Trash2')+tr('删除'),'danger',id)
  ],tr('工作流操作'))
})
$('sidebar').addEventListener('scroll',hideCanvasMenu,true)
function onCanvasBackground(target){
  return target&&board.contains(target)&&!target.closest('[data-node],[data-do],.float,#canvasMenu,#minimap')
}
board.addEventListener('contextmenu',async event=>{
  if(event.target.matches('input'))return
  event.preventDefault()
  if(previewFrames)return
  const card=event.target.closest('[data-node]')
  const edge=event.target.closest('.hit,#wireInsert')
  const plan=Number(event.target.closest('[data-plan]')?.dataset.plan??-1)
  hideWireInsert()
  if(card&&!multi.has(card.dataset.node))chooseNode(card.dataset.node,plan)
  const n=card&&getNode(card.dataset.node)
  hideCanvasMenu()
  const context=menuContext={point:canvasPoint(event.clientX,event.clientY),node:n}
  const items=[]
  if(n){
    const work=plan<0?scope(n):livePlanPlatforms(n,plan)
    context.work=work
    const options=await executionOptions(n,scope(n),true)
    if(context!==menuContext||modal.open||storage.busy||getNode(n.id)!==n)return
    const ready=options?.ready.some(item=>item.node===n&&work.includes(item.i))
    if(ready)items.push(button('runNode',icon('Play')+tr('执行此节点'),'',n.id))
    if(work.some(i=>currentRun(n,i)?.status==='review'))items.push(button('reviewNode',icon('ListChecks')+tr('验收此节点'),'',n.id))
    if(options?.actions.some(item=>item.index===plan&&item.candidate)){
      items.push(button('runCandidate',icon('Play')+tr('执行候选方案'),'',String(plan)))
    }
    const index=sharedPlanIndex(n,work)
    const canRerun=options?.actions.some(item=>item.index===index&&!item.candidate)??false
    const actions=planActions(n,index,true,canRerun)
    if(actions)items.push(actions)
    if(!multi.size&&!n.unconfigured){
      const childAction=subflowAction(n,plan>=0?plan:shownIndex(n),true)
      if(childAction)items.push(childAction)
    }
    if(items.length)items.push('<hr>')
  }
  if(card&&multi.size){
    items.push(button('duplicate',icon('Copy')+tr('复制选中节点')))
    items.push(groupAction(),'<hr>',button('removeSelection',icon('Trash2')+tr('删除所选节点'),'danger'))
  }else if(card){
    const insideGroup=card.classList.contains('expanded')&&scope(n).length
    if(insideGroup)items.push(button('parallel',icon('Plus')+tr('添加空白方案')))
    items.push(button('append',icon('Plus')+tr('添加后续节点'),'',n.id),
      button('rename',icon('FilePenLine')+`${tr('重命名')}<kbd>${tr('双击名称')}</kbd>`),
      button('configure',icon('FilePenLine')+(n.unconfigured?tr('配置节点'):tr('编辑节点'))))
    items.push(button('duplicate',icon('Copy')+`${tr('复制节点')}<kbd>`+shortcut('D')+'</kbd>'))
    items.push(button('fitTitle',icon('Scan')+tr('卡片适应标题')))
    if(Object.keys(cardSize(n,card.classList.contains('expanded'))).length){
      items.push(button('resetSize',icon('RotateCcw')+tr('恢复默认大小')))
    }
    if(n.group)items.push(button('selectGroup',icon('Group')+tr('选中整组'),'',n.group))
    if(!insideGroup&&!n.unconfigured&&scope(n).length)items.push(button('parallel',icon('GitBranchPlus')+tr('新建平行方案')))
    items.push('<hr>',button('deleteNode',icon('Trash2')+tr('删除节点'),'danger'))
  }else{
    items.push(button('place',icon('Plus')+`${tr('添加空白节点')}<kbd>${tr('双击')}</kbd>`))
    if(edge)items.push(button('insert',icon('Plus')+tr('在连线中插入节点'),'',edge.dataset.id),button('edge',icon('GitBranch')+tr('编辑依赖关系'),'',edge.dataset.id))
    items.push('<hr>',button('fit',icon('Scan')+tr('适应画布')),button('layout',icon('Network')+tr('自动布局')))
  }
  showMenu(event,items,tr('画布操作'))
})
canvasMenu.addEventListener('keydown',event=>{
  if(!['ArrowUp','ArrowDown'].includes(event.key))return
  event.preventDefault()
  const buttons=Array.from(canvasMenu.querySelectorAll('button'))
  const step=event.key==='ArrowUp'?-1:1
  buttons[(buttons.indexOf(event.target)+step+buttons.length)%buttons.length].focus()
})
document.addEventListener('pointerdown',event=>{
  if(!canvasMenu.contains(event.target))hideCanvasMenu()
  if(!projectPicker.contains(event.target)&&!projectAnchor?.contains(event.target))hideProjectGroups()
},true)
document.addEventListener('focusin',event=>{
  if(!projectPicker.contains(event.target)&&event.target!==projectAnchor)hideProjectGroups()
})
window.addEventListener('blur',hideCanvasMenu)
window.addEventListener('blur',()=>hideProjectGroups())
$('sidebar').addEventListener('dblclick',event=>{
  const entry=event.target.closest('[data-do="openFlow"]')
  if(!entry||entry.dataset.id!==active?.id||event.button!==0)return
  clearTimeout(sidebarCloseTimer)
  closeFloatingSidebar()
  setup(false)
})
board.addEventListener('dblclick',event=>{
  if(previewFrames)return
  if(event.button!==0||event.ctrlKey||event.shiftKey||space||tool!=='select')return
  const name=document.elementFromPoint(event.clientX,event.clientY)?.closest('.node .name')
  if(name)return renameNode(name.closest('[data-node]').dataset.node)
  if(onCanvasBackground(event.target)&&onCanvasBackground(document.elementFromPoint(event.clientX,event.clientY))){
    event.preventDefault()
    addBlank(canvasPoint(event.clientX,event.clientY),'','',beforeBackgroundClick)
  }
})
document.addEventListener('click',event=>{
  if(event.target.closest('.resize-grip')){
    const card=event.target.closest('[data-node]')
    return fitCardTitle(getNode(card.dataset.node))
  }
  const button=event.target.closest('[data-do]')
  if(!button)return
  const {do:action,id}=button.dataset
  if(projectPicker.contains(button))hideProjectGroups(true)
  if(action==='viewEvidence')return viewEvidence(button)
  if(canvasMenu.contains(button)){
    const context=menuContext
    hideCanvasMenu()
    if(action==='place')return addBlank(context.point)
    return handle(action,id,context)
  }
  const owner=button.closest('[data-node]')?.dataset.node
  if(action==='canvasRollback'||action==='canvasActivate'){
    chooseNode(button.closest('[data-node]').dataset.node,Number(id))
    if(action==='canvasActivate')runCandidate(currentNode(),Number(id))
    else activate(Number(id))
  }else if(action==='viewFigure'&&owner){
    viewPlanFigure(getNode(owner),Number(id))
  }else if(action==='editPlan'&&owner){
    openPlanDraft(getNode(owner),Number(id))
  }else if(action==='canvasParallel'){
    chooseNode(id,id===selected?focused:-1)
    addPlan()
  }else handle(action,id||'',{trigger:button})
})
board.addEventListener('wheel',event=>{
  if(event.target.closest('.subflow-block:has(.child-task)')&&!event.ctrlKey)return
  event.preventDefault()
  if(drag)return
  hideCanvasMenu()
  const box=board.getBoundingClientRect()
  if(event.ctrlKey||event.metaKey)zoom(Math.exp(-event.deltaY*.008),event.clientX-box.left,event.clientY-box.top)
  else{view.x-=event.deltaX;view.y-=event.deltaY;applyView()}
},{passive:false})
document.addEventListener('keydown',e=>{
  if(!storage.ready||storage.busy||modal.open||e.isComposing)return
  if(!projectPicker.hidden)return projectPickerKeydown(e)
  if(drag){
    if(e.key==='Escape')cancelGesture()
    return
  }
  if(!canvasMenu.hidden){
    if(e.key==='Escape')menuContext?.entry?.focus({preventScroll:true})
    if(e.key==='Escape'||e.key==='Tab')hideCanvasMenu()
    return
  }
  if(e.key==='Escape'||e.key==='Tab')hideCanvasMenu()
  const command=e.metaKey||e.ctrlKey
  if(previewFrames&&e.key==='Escape'){e.preventDefault();clearPreview();return}
  if(active&&!previewFrames&&canvasShortcut(e,command))return
  if(command&&e.code==='KeyZ'&&e.target.matches('input,textarea'))return
  if(command&&['n','z','s'].includes(e.key.toLowerCase())){
    e.preventDefault()
    if(e.code==='KeyN')setup(true)
    if(active&&e.code==='KeyZ')handle(e.shiftKey?'redo':'undo')
    if(active&&e.code==='KeyS')snapshots()
  }
  if(e.key==='Escape')closeFloatingSidebar()
  if(e.key==='Enter'&&e.target.matches('[data-node],[data-plan]')){
    e.preventDefault()
    chooseNode(e.target.closest('[data-node]').dataset.node,Number(e.target.dataset.plan??-1))
  }
  if(e.code==='Space'&&e.target===document.body){space=true;board.classList.add('hand');e.preventDefault()}
})
document.addEventListener('keyup',e=>{if(e.code==='Space'){space=false;board.classList.toggle('hand',tool==='hand')}})
window.addEventListener('resize',()=>{if(!storage.ready||storage.busy)return;cancelGesture();if(compact())hiddenInfo=true;render(true)})
themeQuery.addEventListener('change',()=>{
  if(appAppearance==='自动'){
    applyAppearance(appAppearance)
    if(storage.ready)paintMap()
  }
})
window.addEventListener('storage',event=>{
  if(event.key!==appearanceKey)return
  applyAppearance(event.newValue)
  const choice=projectPicker.querySelector('input[value="'+appAppearance+'"]')
  if(choice)choice.checked=true
  const select=modal.querySelector('select[name="theme"]')
  if(select)select.selectedIndex=appearances.indexOf(appAppearance)
  if(storage.ready)paintMap()
})
document.addEventListener('devflow-language',()=>{
  if(!storage.ready)return
  if(storage.noGroup)data.project=tr('选择项目组')
  hideProjectGroups()
  hideCanvasMenu()
  shell()
  if(active){
    draw()
    inspect()
    const preview=turns.get(active.id)?.preview
    if(preview&&previewFrames)showProposal(preview)
  }
})
window.addEventListener('DOMContentLoaded',async()=>{
  await startStorage()
  if(!storage.ready)return
  requestAnimationFrame(()=>app.classList.add('ready'))
  new ResizeObserver(()=>{
    if(drag||!active)return
    if(isFitted())fit()
    else paintMap()
  }).observe(board)
})
