'use strict'

function canvasShortcut(event,command){
  const {code,key,target}=event
  if(command&&code==='KeyK'){
    event.preventDefault()
    target.blur()
    showCommands()
    return true
  }
  if(target.matches('input,textarea,select')||target.isContentEditable)return false
  if(command&&code==='KeyC'&&(!currentNode()||!window.getSelection().isCollapsed))return false
  let action
  if(command){
    const shortcuts={
      KeyA:()=>selectNodes(active.nodes.map(n=>n.id)),
      KeyG:()=>groupNodes(!event.shiftKey),
      KeyD:()=>duplicateNodes(),
      KeyC:()=>{copyNodes();toast(tr('已复制 ')+nodeClipboard.nodes.length+tr(' 个节点'))},
      KeyV:()=>duplicateNodes(true)
    }
    action=shortcuts[code]
  }else if(key==='Escape'&&(selected!==null||tool!=='select')){
    action=()=>{tool='select';chooseNode(null)}
  }else if(!currentNode())return false
  else if(key==='Delete'||key==='Backspace')action=removeNodes
  else if(key==='F2')action=()=>renameNode(selected)
  if(!action)return false
  event.preventDefault()
  if(!event.repeat)action()
  return true
}

let commandResults=[],commandCursor=0
function showCommands(){
  const actions=[
    ['add','Plus',tr('添加空白节点'),tr('双击画布')],
    ['focusPrompt','Sparkles',tr('聚焦编排输入框')],
    ['box','BoxSelect',tr('框选节点'),tr('Shift 拖动')],
    ['map','Map',mapVisible()?tr('隐藏小地图'):tr('显示小地图')],
    ['fit','Scan',tr('适应画布')],
    ['layout','Network',tr('自动布局')],
    ['snap','Camera',tr('工作流快照'),shortcut('S')],
    ['settings','Settings2',tr('工作流设置')],
    ['newCategory','Plus',tr('添加组别')],
    ['project','Box',tr('切换或新建项目组')],
    ['editGroup','Layers',tr('项目组配置与开发平台')],
    ['worktreeStorage','Database',tr('工作区空间')]
  ]
  if(currentNode())actions.push(['duplicate','Copy',tr('复制所选节点'),shortcut('D')])
  if(multi.size)actions.push(['group','Group',tr('编组'),shortcut('G')],['ungroup','Ungroup',tr('取消编组'),shortcut('G',true)])
  else if(currentNode()){
    actions.push(['rename','FilePenLine',tr('重命名节点'),'F2'],['fitTitle','Scan',tr('卡片适应标题')])
    const expanded=frames.get(selected).el.classList.contains('expanded')
    if(Object.keys(cardSize(currentNode(),expanded)).length)actions.push(['resetSize','RotateCcw',tr('恢复默认大小')])
  }
  const choices=actions.map(([id,shape,title,key])=>({section:tr('命令'),shape,title,key,run:()=>handle(id,'')}))
  for(const n of active.nodes){
    choices.push({section:tr('节点'),shape:n.icon,title:nodeLabel(n),info:labelState[stateOf(n)],run:()=>locateNode(n.id)})
    n.plans.forEach((plan,i)=>{
      const live=plan.targets.some(t=>nodeRole(n,t)!=='跳过'&&n.live[t]===i)
      const info=live?tr('现行'):planStatus(n,plan,false)
      const title=nodeLabel(n)+tr(' · 方案 ')+planLetter(n,i)+' · '+planTitle(plan)
      choices.push({section:tr('方案'),shape:'GitBranch',title,info,run:()=>{
        if(outsidePlatform(n)||!visiblePlatforms(n).some(t=>plan.targets.includes(t)))platform=-1
        if(plan.unconfigured)return openPlanDraft(n,i)
        chooseNode(n.id,i)
        revealNode(n.id)
      }})
    })
  }
  dialog(tr('搜索与命令'),`<div class="col commands">
    <input id="query" autocomplete="off" placeholder="${tr('搜索节点、废案或命令')}" aria-label="${tr('搜索节点、方案或命令')}">
    <div id="matches" class="command-list"></div>
    <small class="muted">${tr('↑ ↓ 选择　 ↵ 打开　 Esc 关闭')}</small></div>`)
  const query=$('query'),matches=$('matches')
  function search(){
    const terms=query.value.toLowerCase().trim().split(/\s+/)
    commandResults=choices.filter(entry=>{
      const text=[entry.title,entry.info,entry.section].join(' ').toLowerCase()
      return terms.every(term=>text.includes(term))
    })
    commandCursor=0
    let section=''
    matches.innerHTML=commandResults.map((entry,i)=>{
      const title=entry.section!==section?`<h3>${entry.section}</h3>`:''
      section=entry.section
      const suffix=entry.key?`<kbd>${entry.key}</kbd>`:entry.info?tag(entry.info):''
      return title+button('commandResult',icon(entry.shape)+ell(entry.title)+suffix,i===0?'chosen':'',String(i))
    }).join('')||`<div class="empty">${tr('没有匹配的节点、方案或命令')}</div>`
    matches.scrollTop=0
  }
  query.addEventListener('input',search)
  query.addEventListener('keydown',event=>{
    if(event.isComposing||!['ArrowDown','ArrowUp','Enter'].includes(event.key))return
    event.preventDefault()
    if(!commandResults.length)return
    if(event.key==='Enter')return executeCommand(commandCursor)
    const buttons=matches.querySelectorAll('button')
    buttons[commandCursor].classList.remove('chosen')
    const delta=event.key==='ArrowDown'?1:-1
    commandCursor=(commandCursor+delta+buttons.length)%buttons.length
    buttons[commandCursor].classList.add('chosen')
    buttons[commandCursor].scrollIntoView({block:'nearest'})
  })
  search()
}
function executeCommand(index){
  const entry=commandResults[index]
  if(!entry)return
  modal.close()
  commandResults=[]
  entry.run()
}
