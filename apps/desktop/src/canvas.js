'use strict'

function bounds(boxes){
  const x=Math.min(...boxes.map(b=>b.x)),y=Math.min(...boxes.map(b=>b.y))
  const right=Math.max(...boxes.map(b=>b.x+b.w)),bottom=Math.max(...boxes.map(b=>b.y+b.h))
  return {x,y,w:right-x,h:bottom-y}
}

// The expanded plan group has its own size, so collapsing it restores the compact card.
function cardSize(node,expanded){
  const w=expanded?'expandedWidth':'cardWidth'
  const h=expanded?'expandedHeight':'cardHeight'
  const size={}
  if(Number.isFinite(node[w])&&node[w]>(expanded?520:width))size[w]=Math.min(800,Math.round(node[w]))
  if(Number.isFinite(node[h])&&node[h]>height)size[h]=Math.min(expanded?1600:800,Math.round(node[h]))
  return size
}
function cardSizeStyle(node,expanded){
  const size=cardSize(node,expanded)
  const w=expanded?size.expandedWidth:size.cardWidth
  const h=expanded?size.expandedHeight:size.cardHeight
  let style=w?'--card-width:'+w+'px;':''
  if(h){
    const lines=1+Math.floor((h-height)/20)
    style+='--card-height:'+h+'px;--summary-lines:'+lines+';'
  }
  return style
}
function setCardSize(node,dimensions){
  const {el}=frames.get(node.id)
  const expanded=el.classList.contains('expanded')
  const previous=cardSize(node,expanded)
  const size=cardSize(dimensions,expanded)
  const keys=expanded?['expandedWidth','expandedHeight']:['cardWidth','cardHeight']
  if(keys.every(key=>previous[key]===size[key]))return
  checkpoint()
  for(const key of Object.keys(previous))delete node[key]
  Object.assign(node,size)
  render()
}
function fitCardTitle(node){
  const {el,w}=frames.get(node.id)
  const name=el.querySelector('.name')
  const padding=w-name.offsetWidth
  name.style.cssText='flex:none;white-space:nowrap'
  const full=padding+name.offsetWidth+2
  name.style.cssText=''
  const expanded=el.classList.contains('expanded')
  const key=expanded?'expandedWidth':'cardWidth'
  const minWidth=el.classList.contains('plan-group')?262:width
  setCardSize(node,full>minWidth?{[key]:full}:{})
  revealNode(node.id)
}
function resizeCard(dx,dy){
  const {node,initial,view}=drag
  const {el,w,h}=initial
  const expanded=el.classList.contains('expanded')
  const minWidth=expanded?520:el.classList.contains('plan-group')?262:width
  const widthKey=expanded?'expandedWidth':'cardWidth'
  const heightKey=expanded?'expandedHeight':'cardHeight'
  const size=cardSize(node,expanded)
  // The frame grows about its connection axis. Ignore small off-axis movement.
  if(Math.abs(dx)>4){
    const right=initial.x+w+dx/view.k
    const center=Math.min(node.x+width/2,initial.x+w/2)
    const next=Math.round(Math.min(2*(right-center),right-(initial.leftLimit??-Infinity)))
    size[widthKey]=next>minWidth?next:0
  }
  if(Math.abs(dy)>Math.max(4,Math.abs(dx)*.15)){
    const room=initial.centerRoom
    const bottom=Math.max(h/2,h-room)+dy/view.k
    size[heightKey]=Math.min(2*bottom,bottom+room)
  }
  drag.size=size
  el.style.cssText=cardSizeStyle(size,expanded)
  reflowCards()
  paintMap()
}
function selectNodes(ids){
  multi=new Set(ids)
  if(multi.size<2)return chooseNode(ids[0]??null)
  selected=ids[0]
  hiddenInfo=false
  focused=-1
  tab=0
  render()
}
function clearSingletonGroups(nodes){
  const counts=new Map()
  for(const n of nodes)if(n.group)counts.set(n.group,(counts.get(n.group)||0)+1)
  for(const n of nodes)if(counts.get(n.group)===1)delete n.group
}
function groupNodes(create){
  if(!multi.size)return
  checkpoint()
  const group=uid()
  for(const n of selection()){
    if(create)n.group=group
    else delete n.group
  }
  clearSingletonGroups(active.nodes)
  render()
  toast(create?tr('已编组，拖动组内节点可整体移动'):tr('已取消编组'))
}
function groupAction(classes=''){
  const group=currentNode().group
  const together=group&&selection().every(n=>n.group===group)
  return together?button('ungroup',icon('Ungroup')+tr('取消编组'),classes)
    :button('group',icon('Group')+tr('编组'),classes)
}
function drawGroups(){
  const groups=new Map()
  for(const n of active.nodes){
    if(!n.group)continue
    if(!groups.has(n.group))groups.set(n.group,[])
    groups.get(n.group).push(frames.get(n.id))
  }
  const outlines=[]
  for(const [id,boxes] of groups){
    if(boxes.length<2)continue
    const rect=bounds(boxes)
    const style=`left:${rect.x-14}px;top:${rect.y-16}px;width:${rect.w+28}px;height:${rect.h+32}px`
    outlines.push(`<div class="node-group" style="${style}">
      ${button('selectGroup',icon('Group',13)+tr('节点组 · ')+boxes.length,'',id,tr('选中整组'))}</div>`)
  }
  $('groups').innerHTML=outlines.join('')
}
function inspectSelection(){
  const items=selection()
  const count=active.edges.filter(([a,b])=>multi.has(a)&&multi.has(b)).length
  $('inspector').innerHTML=`<div class="inspect-head between">
    <span class="inspect-title">${tr('已选')} ${items.length} ${tr('个节点')}</span>${actionIcon('single','X',tr('退出多选'),selected)}</div>
    <div class="scroll stack">
      <div class="two">${groupAction('btn')}${button('duplicate',icon('Copy')+tr('复制'),'btn')}</div>
      <div class="col">
        <div class="between"><h3>${tr('选中范围')}</h3>${tag(count+tr(' 条内部连线'))}</div>
        ${items.map(n=>button('single',badge(n,15)+ell(nodeLabel(n))+icon('ChevronRight',14),'item selection-item',n.id)).join('')}
      </div>
      <p class="small muted">${tr('Shift 点按可增减选择。拖动任意选中节点可整体移动，按住 ⌥ 可暂时关闭吸附。')}</p>
      ${button('removeSelection',icon('Trash2',15)+tr('删除所选节点'),'btn danger')}
    </div>`
}

let nodeClipboard=null
function copyNodes(){
  const nodes=selection()
  if(!nodes.length)return
  const edges=active.edges.filter(([a,b])=>isSelected(a)&&isSelected(b))
  nodeClipboard=copy({nodes,edges})
}
function duplicateNodes(paste=false){
  if(!paste&&!currentNode())return
  if(!paste)copyNodes()
  if(!nodeClipboard)return
  const {nodes,edges}=copy(nodeClipboard)
  const ids=new Map(),groups=new Map()
  const leftmost=nodes.reduce((a,b)=>a.x<=b.x?a:b)
  const nodeWidth=n=>frames.get(n.id)?.w??cardSize(n,false).cardWidth??width
  const step=Math.max(...nodes.map(nodeWidth))+52
  let shift=step
  // Duplicate the selected subgraph as new work, excluding previous run records.
  while(nodes.some(n=>active.nodes.some(t=>{
    const span=(nodeWidth(n)+frames.get(t.id).w)/2
    return Math.abs(n.x+shift-t.x)<span+24&&Math.abs(n.y-t.y)<rowPitch
  }))){
    shift+=step
  }
  for(const n of nodes){
    ids.set(n.id,uid())
    n.id=ids.get(n.id)
    n.x+=shift
    n.history=[]
    delete n.acceptedRuns
    for(const plan of n.plans)plan.id=uid()
    if(n.name.trim())n.name=n.name.slice(0,67)+tr(' · 副本')
    if(!n.unconfigured)n.states=platformIds().map(()=>'ready')
    if(n.group){
      if(!groups.has(n.group))groups.set(n.group,uid())
      n.group=groups.get(n.group)
    }
  }
  clearSingletonGroups(nodes)
  checkpoint()
  active.nodes.push(...nodes)
  active.edges.push(...edges.map(([a,b])=>[ids.get(a),ids.get(b)]))
  record(tr('复制节点'),nodes.length+tr(' 个节点，')+edges.length+tr(' 条内部连线'))
  selectNodes(nodes.map(n=>n.id))
  revealNode(leftmost.id)
}
function renameNode(id){
  if(!getNode(id)||$('nodeName'))return
  chooseNode(id)
  const node=getNode(id),name=frames.get(id).el.querySelector('.name')
  const input=document.createElement('input')
  input.id='nodeName'
  input.maxLength=72
  input.value=node.name
  input.placeholder=tr('节点名称')
  input.setAttribute('aria-label',tr('重命名节点'))
  name.style.minHeight=name.offsetHeight+'px'
  name.replaceChildren(input)
  let cancel=false
  input.addEventListener('keydown',event=>{
    event.stopPropagation()
    if(event.isComposing)return
    if(event.key==='Enter'||event.key==='Escape'){
      event.preventDefault()
      cancel=event.key==='Escape'
      input.blur()
    }
  })
  input.addEventListener('blur',()=>{
    const value=input.value.trim()
    if(!cancel&&!node.unconfigured&&value&&value!==node.name){
      name.style.minHeight=''
      refreshCardName(node)
      return modifyWorkflow({UpdateNode:{node:id,fields:{name:value}}},()=>finish(tr('节点已重命名')))
    }
    if(!cancel&&value!==node.name&&(value||node.unconfigured)){
      checkpoint()
      const old=nodeLabel(node)
      node.name=value
      record(tr('节点重命名'),old+' → '+nodeLabel(node),node)
      $('tools').querySelector('[data-do=undo]').disabled=false
      $('tools').querySelector('[data-do=redo]').disabled=true
      inspect()
      save()
    }
    name.style.minHeight=''
    refreshCardName(node)
  },{once:true})
  input.focus({preventScroll:true})
  input.select()
}

const wireInsert=$('wireInsert')
wireInsert.innerHTML=icon('Plus',16)
let insertPath=null

function hideWireInsert(){
  if(!insertPath)return
  insertPath.hit.classList.remove('highlight')
  wireInsert.hidden=true
  insertPath=null
}

// Allow a straight trip from the last point on the curve to the button.
// Measure in screen pixels so neither zoom nor pointer speed affects the tolerance.
function onInsertPath(x,y){
  const {fromX,fromY,toX,toY}=insertPath
  const dx=toX-fromX,dy=toY-fromY
  const progress=((x-fromX)*dx+(y-fromY)*dy)/(dx*dx+dy*dy||1)
  const t=Math.max(0,Math.min(1,progress))
  return Math.hypot(x-fromX-t*dx,y-fromY-t*dy)<=20
}

function hoverWire(event){
  if(drag||event.buttons||!canvasMenu.hidden||wireInsert.contains(event.target))return
  const hit=event.target.closest('.hit')
  const {clientX,clientY}=event
  if(insertPath&&hit!==insertPath.hit){
    if(onInsertPath(clientX,clientY))return
    hideWireInsert()
  }
  if(!hit)return
  if(!insertPath){
    const midpoint=hit.getPointAtLength(hit.getTotalLength()/2)
    const x=view.x+midpoint.x*view.k,y=view.y+midpoint.y*view.k
    const box=board.getBoundingClientRect()
    insertPath={hit,toX:box.left+x,toY:box.top+y}
    hit.classList.add('highlight')
    wireInsert.style.left=x+'px'
    wireInsert.style.top=y+'px'
    wireInsert.dataset.id=hit.dataset.id
    wireInsert.hidden=false
  }
  insertPath.fromX=clientX
  insertPath.fromY=clientY
}
board.addEventListener('pointermove',hoverWire)
board.addEventListener('pointerleave',hideWireInsert)
window.addEventListener('blur',hideWireInsert)

function wireDestination(event,source){
  const target=document.elementFromPoint(event.clientX,event.clientY)
  const card=target?.closest('[data-node]')
  if(card){
    const id=card.dataset.node
    return {card,id,issue:connectionIssue(source,id)}
  }
  if(onCanvasBackground(target))return {point:canvasPoint(event.clientX,event.clientY)}
  return {issue:tr('移回画布或松开取消')}
}
function clearTarget(){
  board.querySelector('.drop-ok,.drop-error')?.classList.remove('drop-ok','drop-error')
}
function previewConnection(event){
  const source=drag.node.id
  const {card,id,issue}=wireDestination(event,source)
  const wire=$('previewWire'),hint=$('wireHint')
  const target=card?frames.get(id):{...canvasPoint(event.clientX,event.clientY),w:0,above:0}
  clearTarget()
  if(card)card.classList.add(issue?'drop-error':'drop-ok')
  wire.setAttribute('d',curve(frames.get(source),target,card?routingRows():[]))
  const state=issue?'error':card?'valid':'new'
  wire.dataset.state=state
  hint.dataset.state=state
  const message=issue||(card?tr('松开即可连接 · ')+nodeLabel(getNode(id)):tr('松开创建后续节点'))
  if(hint.textContent!==message)hint.textContent=message
  hint.hidden=false
  const box=board.getBoundingClientRect()
  const x=event.clientX-box.left,y=event.clientY-box.top
  hint.style.left=Math.max(6,Math.min(x+15,box.width-hint.offsetWidth-8))+'px'
  hint.style.top=Math.max(6,y<54?y+18:y-hint.offsetHeight-15)+'px'
}

// All thresholds are measured in screen pixels so snapping feels the same at any zoom.
function axisSnap(rect,others,axis,size,cross,span){
  const threshold=5/view.k
  let best=null
  const nearby=[]
  const start=rect[axis],end=start+rect[size]
  function consider(delta,lines){
    if(Math.abs(delta)>threshold)return
    if(!best||Math.abs(delta)<Math.abs(best.delta)-0.01)best={delta,lines}
    else if(Math.abs(delta-best.delta)<0.01&&lines[0].distance)best.lines.push(...lines)
  }
  for(const box of others){
    const lo=Math.min(box[cross],rect[cross])-12
    const hi=Math.max(box[cross]+box[span],rect[cross]+rect[span])+12
    for(const ratio of [0,.5,1]){
      const line=box[axis]+box[size]*ratio
      consider(line-start-rect[size]*ratio,[{axis,at:line,lo,hi}])
    }
    if(box[cross]<rect[cross]+rect[span]&&box[cross]+box[span]>rect[cross])nearby.push(box)
  }
  const before=nearby.filter(b=>b[axis]+b[size]<=start).sort((a,b)=>b[axis]+b[size]-a[axis]-a[size])
  const after=nearby.filter(b=>b[axis]>=end).sort((a,b)=>a[axis]-b[axis])
  const gap=(lo,hi)=>({axis:cross,at:rect[cross]+rect[span]/2,lo,hi,distance:Math.round(hi-lo)})
  const left=before[0],right=after[0]
  if(left&&right){
    const a=left[axis]+left[size],b=right[axis]
    const delta=(b-end-(start-a))/2
    consider(delta,[gap(a,start+delta),gap(end+delta,b)])
  }
  for(const [first,second] of [before,after]){
    if(!second)continue
    const a=first===left?second:first,b=first===left?first:second
    const from=a[axis]+a[size],to=b[axis],space=to-from
    if(space<=0)continue
    if(first===left){
      const base=b[axis]+b[size]
      consider(base+space-start,[gap(from,to),gap(base,base+space)])
    }else{
      const base=a[axis]
      consider(base-space-end,[gap(from,to),gap(base-space,base)])
    }
  }
  return best
}
function snapMove(dx,dy,free){
  const guides=$('guides')
  guides.replaceChildren()
  if(free)return {dx,dy}
  const rect={...drag.bounds,x:drag.bounds.x+dx,y:drag.bounds.y+dy}
  const x=axisSnap(rect,drag.others,'x','w','y','h')
  const y=axisSnap(rect,drag.others,'y','h','x','w')
  for(const guide of [...(x?.lines||[]),...(y?.lines||[])]){
    const el=document.createElement('div')
    const length=guide.hi-guide.lo
    el.className='guide '+guide.axis
    el.style.cssText=guide.axis==='x'?`left:${guide.at}px;top:${guide.lo}px;height:${length}px`
      :`left:${guide.lo}px;top:${guide.at}px;width:${length}px`
    if(guide.distance)el.innerHTML=`<span>${guide.distance}</span>`
    guides.append(el)
  }
  return {dx:dx+(x?.delta||0),dy:dy+(y?.delta||0)}
}

function movingNodes(node){
  const ids=multi.has(node.id)?multi:new Set([node.id])
  const groups=new Set(active.nodes.filter(n=>ids.has(n.id)&&n.group).map(n=>n.group))
  return active.nodes.filter(n=>ids.has(n.id)||groups.has(n.group))
}
// Choosing a card rebuilds its DOM before the browser can dispatch dblclick.
let cardTap=null
let backgroundClick=false,beforeBackgroundClick
function startGesture(event){
  backgroundClick=false
  if(!wireInsert.contains(event.target))hideWireInsert()
  if(drag||event.button!==0||event.ctrlKey||event.target.closest('[data-do],.port.in,.float,#canvasMenu,#minimap,input'))return
  if(document.activeElement.closest('#draftForm,#nodeName,#composer'))document.activeElement.blur()
  const card=event.target.closest('[data-node]')
  const node=card&&getNode(card.dataset.node)
  const index=Number(event.target.closest('[data-plan]')?.dataset.plan??-1)
  let mode='pan'
  if(!previewFrames&&!space&&tool!=='hand'){
    if(event.target.closest('.resize-grip'))mode='resize'
    else if(node)mode=event.target.closest('.out')?'wire':'move'
    else if(tool==='box'||event.shiftKey)mode='box'
  }
  const onName=!!event.target.closest('.name')
  const groupSpace=event.target.matches('.plan-group.expanded,.expanded .group-title')&&scope(node).length>0
  const target=onName?'name':groupSpace?'group':null
  if(!target||event.shiftKey)cardTap=null
  const background=!previewFrames&&!space&&tool!=='hand'&&onCanvasBackground(event.target)
  drag={node,index,mode,target,background,id:event.pointerId,x:event.clientX,y:event.clientY,view:{...view},moved:false,shift:event.shiftKey}
  if(mode==='box')drag.origin=canvasPoint(event.clientX,event.clientY)
  if(mode==='resize')drag.initial=frames.get(node.id)
  board.setPointerCapture(event.pointerId)
  event.preventDefault()
}
function drawMarquee(){
  // Both the anchor and card frames stay in canvas coordinates as the view scrolls.
  const x=(drag.pointerX-view.x)/view.k,y=(drag.pointerY-view.y)/view.k
  const left=Math.min(x,drag.origin.x),right=Math.max(x,drag.origin.x)
  const top=Math.min(y,drag.origin.y),bottom=Math.max(y,drag.origin.y)
  const box=$('marquee')
  box.hidden=false
  box.style.cssText=`left:${left*view.k+view.x}px;top:${top*view.k+view.y}px;width:${(right-left)*view.k}px;height:${(bottom-top)*view.k}px`
  drag.ids=[]
  for(const [id,frame] of frames){
    const hit=frame.x+frame.w>=left&&frame.x<=right&&frame.y+frame.h>=top&&frame.y<=bottom
    frame.el.classList.toggle('boxed',hit)
    if(hit)drag.ids.push(id)
  }
}
function marqueeSpeed(position,size){
  const edge=Math.min(48,size/3)
  const distance=Math.min(position,size-position)
  if(distance>=edge)return 0
  const speed=900*(1-distance/edge)**2
  return position<edge?speed:-speed
}
// Keep the current offset if the user has already panned past the last card.
function marqueeStep(offset,delta,min,max){
  if(delta>0)return Math.min(delta,Math.max(0,max-offset))
  return Math.max(delta,Math.min(0,min-offset))
}
function panMarquee(time){
  drag.panFrame=null
  const seconds=Math.min(50,Math.max(0,time-drag.panTime))/1000
  drag.panTime=time
  const {bounds,rect,speedX,speedY}=drag
  // Stop each axis independently once the last card clears the edge.
  const minX=rect.width-64-(bounds.x+bounds.w)*view.k
  const minY=rect.height-64-(bounds.y+bounds.h)*view.k
  const maxX=64-bounds.x*view.k
  const maxY=drag.topInset-bounds.y*view.k
  const dx=marqueeStep(view.x,speedX*seconds,minX,maxX)
  const dy=marqueeStep(view.y,speedY*seconds,minY,maxY)
  if(!dx&&!dy&&seconds>0)return
  view.x+=dx
  view.y+=dy
  applyView()
  drawMarquee()
  drag.panFrame=requestAnimationFrame(panMarquee)
}
function updateMarquee(event,ending=false){
  const rect=board.getBoundingClientRect()
  drag.pointerX=Math.max(0,Math.min(rect.width,event.clientX-rect.left))
  drag.pointerY=Math.max(0,Math.min(rect.height,event.clientY-rect.top))
  drawMarquee()
  if(ending||!drag.bounds)return
  drag.rect=rect
  drag.speedX=marqueeSpeed(drag.pointerX,rect.width)
  drag.speedY=marqueeSpeed(drag.pointerY,rect.height)
  if(!drag.speedX&&!drag.speedY){
    if(drag.panFrame!=null)cancelAnimationFrame(drag.panFrame)
    drag.panFrame=null
  }else if(drag.panFrame==null){
    drag.panTime=performance.now()
    drag.panFrame=requestAnimationFrame(panMarquee)
  }
}
function moveGesture(event){
  if(!drag||event.pointerId!==drag.id)return
  const dx=event.clientX-drag.x,dy=event.clientY-drag.y
  if(!drag.moved&&Math.hypot(dx,dy)<4)return
  if(!drag.moved){
    cardTap=null
    if(drag.mode==='box'&&frames.size){
      drag.bounds=bounds([...frames.values()])
      drag.topInset=Math.max(64,canvasTop())
    }
    if(drag.mode==='move'){
      drag.items=movingNodes(drag.node)
      const moving=new Set(drag.items.map(n=>frames.get(n.id)))
      drag.bounds=bounds([...moving])
      drag.others=[...frames.values()].filter(frame=>!moving.has(frame))
      for(const frame of moving)frame.el.classList.add('moving')
    }
    board.classList.toggle('wiring',drag.mode==='wire')
    board.classList.toggle('dragging',drag.mode==='pan')
    if(drag.mode==='resize'){
      board.classList.add('resizing')
      drag.initial.el.classList.add('resizing')
    }
    drag.moved=true
  }
  switch(drag.mode){
    case 'resize':resizeCard(dx,dy);break
    case 'wire':previewConnection(event);break
    case 'box':updateMarquee(event);break
    case 'pan':
      view.x=drag.view.x+dx
      view.y=drag.view.y+dy
      applyView()
      break
    case 'move':{
      const delta=snapMove(dx/view.k,dy/view.k,event.altKey)
      for(const n of drag.items)positionCard({...n,x:n.x+delta.dx,y:n.y+delta.dy})
      wires()
      paintMap()
      break
    }
  }
}
function clearGesture(){
  const last=drag
  if(last.panFrame!=null)cancelAnimationFrame(last.panFrame)
  drag=null
  if(board.hasPointerCapture(last.id))board.releasePointerCapture(last.id)
  board.classList.remove('wiring','dragging','resizing')
  last.initial?.el.classList.remove('resizing')
  clearTarget()
  for(const el of board.querySelectorAll('.moving,.boxed'))el.classList.remove('moving','boxed')
  $('wireHint').hidden=true
  $('marquee').hidden=true
  $('guides').replaceChildren()
  $('previewWire').removeAttribute('d')
  return last
}
function cancelGesture(event){
  if(event?.type==='blur'){
    space=false
    board.classList.toggle('hand',tool==='hand')
  }
  if(!drag||event?.pointerId!=null&&drag.id!==event.pointerId)return
  const last=clearGesture()
  if(last.mode==='pan'||last.mode==='box')view=last.view
  if(last.moved)draw()
}
function endGesture(event){
  if(!drag||drag.id!==event.pointerId)return
  if(drag.mode==='box'&&drag.moved)updateMarquee(event,true)
  const dest=drag.mode==='wire'&&drag.moved?wireDestination(event,drag.node.id):null
  const last=clearGesture()
  const node=last.node
  if(last.mode==='resize'){
    if(last.moved)setCardSize(node,last.size)
    else fitCardTitle(node)
  }else if(last.mode==='wire'){
    if(!last.moved)return toast(tr('拖到节点建立依赖，拖到空白处创建后续节点'))
    if(dest.issue)return toast(dest.issue)
    if(dest.id)connect(node.id,dest.id)
    else addBlank(dest.point,node.id)
  }else if(last.mode==='move'){
    if(last.moved){
      // During a drag only frames move. Commit all positions as one undo step.
      checkpoint()
      for(const n of last.items){
        const frame=frames.get(n.id)
        n.x=frame.x+(frame.w-width)/2
        n.y=frame.y-frame.dy
      }
      if(last.items.length>1)selectNodes(last.items.map(n=>n.id))
      else chooseNode(node.id,node.id===selected?focused:last.index)
    }else if(last.shift){
      const ids=new Set(multi.size?multi:selection().map(n=>n.id))
      if(ids.has(node.id))ids.delete(node.id)
      else ids.add(node.id)
      selectNodes([...ids])
    }else if(last.target&&cardTap?.node===node&&cardTap.target===last.target&&event.timeStamp-cardTap.time<500
        &&Math.hypot(event.clientX-cardTap.x,event.clientY-cardTap.y)<6){
      cardTap=null
      if(last.target==='name')renameNode(node.id)
      else addPlan()
    }else{
      if(last.target)cardTap={node,target:last.target,time:event.timeStamp,x:event.clientX,y:event.clientY}
      chooseNode(node.id,last.index)
    }
  }else if(last.mode==='box'&&last.moved){
    selectNodes(last.ids)
  }else if(!last.moved){
    closeFloatingSidebar()
    backgroundClick=last.background
  }
}
board.addEventListener('pointerdown',startGesture)
board.addEventListener('pointermove',moveGesture)
board.addEventListener('pointerup',endGesture)
board.addEventListener('click',event=>{
  if(!backgroundClick||event.detail!==1)return
  // Undoing a double-click addition should restore the selection before its first click.
  beforeBackgroundClick=selectionState()
  if(selected!==null)chooseNode(null)
})
board.addEventListener('pointercancel',cancelGesture)
board.addEventListener('lostpointercapture',cancelGesture)
window.addEventListener('blur',cancelGesture)

const minimap=$('minimap')
const mapHint=minimap.title
let mapPreference=null,mapTransform=null,mapDrag=null
const mapVisible=()=>active?.nodes.length>0&&(mapPreference??(active.nodes.length>7&&board.clientWidth>=760))
function paintMap(){
  minimap.hidden=!mapVisible()
  $('tools').querySelector('[data-do="map"]')?.classList.toggle('active',!minimap.hidden)
  if(minimap.hidden||!frames.size)return
  const ww=minimap.width,hh=minimap.height
  const region={x:-view.x/view.k,y:-view.y/view.k,w:board.clientWidth/view.k,h:board.clientHeight/view.k}
  if(!mapDrag){
    const full=bounds([...frames.values(),region])
    const scale=Math.min((ww-26)/full.w,(hh-26)/full.h)
    mapTransform={scale,x:(ww-full.w*scale)/2-full.x*scale,y:(hh-full.h*scale)/2-full.y*scale}
  }
  const {x,y,scale}=mapTransform
  const ctx=minimap.getContext('2d')
  const css=getComputedStyle(document.documentElement)
  const color=name=>css.getPropertyValue('--'+name)
  ctx.resetTransform()
  ctx.clearRect(0,0,ww,hh)
  ctx.setTransform(scale,0,0,scale,x,y)
  ctx.fillStyle='#6863f30e'
  ctx.fillRect(region.x,region.y,region.w,region.h)
  ctx.lineWidth=2/scale
  ctx.strokeStyle=color('edge')
  for(const line of $('lines').querySelectorAll('.hit'))ctx.stroke(new Path2D(line.getAttribute('d')))
  for(const [id,frame] of frames){
    const {x,y,w,h,el}=frame
    if(isSelected(id)){
      // Keep a one-pixel gap between the selection outline and the status fill.
      const gap=2/scale
      ctx.fillStyle=color('lift')
      ctx.fillRect(x-2*gap,y-2*gap,w+4*gap,h+4*gap)
      ctx.fillStyle=color('bg')
      ctx.fillRect(x-gap,y-gap,w+2*gap,h+2*gap)
    }
    ctx.globalAlpha=el.dataset.state==='skipped' ? 0.5 : 1
    ctx.fillStyle=color(stateColor[el.dataset.state])
    ctx.fillRect(x,y,w,h)
    ctx.globalAlpha=1
  }
  ctx.strokeStyle=color('accent')
  ctx.strokeRect(region.x,region.y,region.w,region.h)
}
function handleMapPointer(event){
  if(!mapTransform||(mapDrag!==null&&mapDrag!==event.pointerId))return
  const box=minimap.getBoundingClientRect()
  const {x,y,scale}=mapTransform
  const px=(event.clientX-box.left-minimap.clientLeft)*minimap.width/minimap.clientWidth
  const py=(event.clientY-box.top-minimap.clientTop)*minimap.height/minimap.clientHeight
  const mx=(px-x)/scale,my=(py-y)/scale
  if(mapDrag===null){
    let hint=mapHint
    for(const frame of frames.values()){
      if(mx>=frame.x&&mx<=frame.x+frame.w&&my>=frame.y&&my<=frame.y+frame.h){
        hint=frame.el.getAttribute('aria-label')
      }
    }
    if(minimap.title!==hint)minimap.title=hint
    return
  }
  view.x=board.clientWidth/2-mx*view.k
  view.y=board.clientHeight/2-my*view.k
  applyView()
}
minimap.addEventListener('pointerdown',event=>{
  if(event.button!==0||drag)return
  event.preventDefault()
  mapDrag=event.pointerId
  minimap.setPointerCapture(mapDrag)
  handleMapPointer(event)
})
minimap.addEventListener('pointermove',handleMapPointer)
minimap.addEventListener('lostpointercapture',()=>{
  mapDrag=null
  paintMap()
})
