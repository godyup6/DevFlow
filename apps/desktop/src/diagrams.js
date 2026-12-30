'use strict'

const diagramKinds=localizedLabels({architecture:'架构图',class:'类图',flow:'流程图',other:'关系图'})
const diagramLabel=diagram=>diagramKinds[diagram.kind]+' · '+diagram.title
const diagramCache=new WeakMap()

// Only render our own geometry. Agent text is escaped for both preview and SVG export.
function diagramSvg(diagram){
  if(diagramCache.has(diagram))return diagramCache.get(diagram)
  const ctx=document.createElement('canvas').getContext('2d')
  const font='-apple-system, BlinkMacSystemFont, Arial, sans-serif'
  const colors={architecture:['#394ac5','#e9eeff'],class:['#6641b4','#f1ebff'],
    flow:['#086d63','#dff7ee'],other:['#195d94','#e1f3ff']}
  const [accent,tint]=colors[diagram.kind]
  const wrap=(value,limit,size,bold=false)=>{
    ctx.font=`${bold?600:400} ${size}px ${font}`
    const lines=[]
    let line=''
    for(const char of value.trim()){
      if(char==='\n'||(line&&ctx.measureText(line+char).width>limit)){
        lines.push(line)
        line=''
      }
      if(char!=='\n')line+=char
    }
    if(line)lines.push(line)
    return lines
  }
  const text=(lines,x,y,step)=>lines.map((line,i)=>
    `<text x="${x}" y="${y+i*step}">${escapeHTML(line)}</text>`).join('')

  // Rank a spanning DAG for layout only. Feedback and cross-layer links
  // stay in the diagram and travel outside the boxes.
  const edges=diagram.edges||[]
  const forward=[],visiting=new Set(),visited=new Set()
  function visit(id){
    if(visited.has(id))return
    visiting.add(id)
    for(const edge of edges){
      if(edge.from!==id||visiting.has(edge.to))continue
      forward.push([id,edge.to])
      visit(edge.to)
    }
    visiting.delete(id)
    visited.add(id)
  }
  for(const node of diagram.nodes)visit(node.id)
  const ranks=levels({nodes:diagram.nodes,edges:forward})
  const rows=[],boxes=new Map()
  const boxWidth=diagram.kind==='class'||diagram.nodes.some(n=>n.members?.length)?256:200
  for(const node of diagram.nodes){
    const rank=ranks.get(node.id)
    const row=rows[rank]??={boxes:[],height:0,labels:[],gap:68}
    const title=wrap(node.label,boxWidth-28,16,true)
    const members=(node.members||[]).flatMap(item=>wrap(item,boxWidth-32,14))
    const header=title.length*21+27
    const h=header+(members.length?members.length*20+20:0)
    const box={rank,title,members,header,h}
    row.boxes.push(box)
    row.height=Math.max(row.height,h)
    boxes.set(node.id,box)
  }
  const stride=boxWidth+42
  const innerWidth=Math.max(...rows.map(row=>row.boxes.length))*stride
  for(const row of rows){
    row.boxes.forEach((box,i)=>box.x=innerWidth/2+(i-(row.boxes.length-1)/2)*stride)
  }
  let gutter=0,top=24
  const paths=edges.map(edge=>{
    const from=boxes.get(edge.from),to=boxes.get(edge.to)
    const row=rows[from.rank]
    const direct=to.rank===from.rank+1
    const link={from,to,direct}
    if(!direct){
      gutter+=20
      link.via=innerWidth+gutter
      if(!to.rank)top=54
    }
    if(edge.label?.trim()){
      const lines=wrap(edge.label,154,13)
      const w=Math.max(...lines.map(line=>ctx.measureText(line).width))+18
      const h=lines.length*17+6
      const x=(from.x+(direct?to.x:link.via))/2
      let offset=20
      for(const label of row.labels){
        if(Math.abs(label.x-x)<(label.w+w)/2+6)offset=Math.max(offset,label.offset+label.h+8)
      }
      link.label={lines,x,offset,w,h}
      row.labels.push(link.label)
      row.gap=Math.max(row.gap,offset+h+22)
    }
    return link
  })
  let y=top
  for(const row of rows){
    for(const box of row.boxes)box.y=y+(row.height-box.h)/2
    row.bottom=y+row.height
    y=row.bottom+row.gap
  }

  const labels=[],wires=paths.map(({from,to,direct,via,label})=>{
    const row=rows[from.rank]
    const mid=row.bottom+(label?label.offset+label.h/2:row.gap/2)
    const bottom=from.y+from.h
    if(label){
      labels.push(`<rect x="${label.x-label.w/2}" y="${mid-label.h/2}" width="${label.w}" height="${label.h}" rx="6" fill="#f3f5fa"/>
        ${text(label.lines,label.x,mid-label.h/2+17,17)}`)
    }
    const d=direct
      ?`M${from.x} ${bottom} V${mid-10} Q${from.x} ${mid} ${from.x+(to.x-from.x)*.15} ${mid}
        H${to.x+(from.x-to.x)*.15} Q${to.x} ${mid} ${to.x} ${mid+10} V${to.y-2}`
      :`M${from.x} ${bottom} V${mid} H${via} V${rows[to.rank].bottom-rows[to.rank].height-16} H${to.x} V${to.y-2}`
    return `<path d="${d}" marker-end="url(#arrow)"/>`
  })
  const cards=[...boxes.values()].map(box=>{
    const left=box.x-boxWidth/2
    const radius=diagram.kind==='flow'?20:10
    return `<g transform="translate(${left} ${box.y})">
      <rect width="${boxWidth}" height="${box.h}" fill="${tint}" rx="${radius}"/>
      <g fill="${accent}" font-size="16" font-weight="600" text-anchor="middle">${text(box.title,boxWidth/2,30,21)}</g>
      ${box.members.length?`<path d="M1 ${box.header} h${boxWidth-2} v${box.h-box.header-7} q0 6 -6 6 H7 q-6 0 -6 -6 Z" fill="#fff"/>
        <g fill="#26334b" font-size="14">${text(box.members,16,box.header+25,20)}</g>`:''}
      <rect width="${boxWidth}" height="${box.h}" rx="${radius}" fill="none" stroke="${accent}" stroke-opacity=".48" stroke-width="1.5"/>
    </g>`
  })
  const width=innerWidth+gutter+24
  const height=rows.at(-1).bottom+(gutter?rows.at(-1).gap:24)
  const svg=`<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" font-family="${font}">
    <title>${escapeHTML(diagram.title)}</title>
    <defs><marker id="arrow" markerWidth="8" markerHeight="8" refX="7" refY="4" orient="auto"><path d="M0 1 L7 4 L0 7 Z" fill="#687899"/></marker></defs>
    <rect width="100%" height="100%" fill="#fff"/>
    <g fill="none" stroke="#687899" stroke-width="1.8" stroke-linejoin="round">${wires.join('')}</g>
    <g fill="#415170" font-size="13" text-anchor="middle">${labels.join('')}</g>
    ${cards.join('')}
  </svg>`
  const xml=svg.replace(/[\u0000-\u0008\u000B\u000C\u000E-\u001F\uFFFE\uFFFF]/g,'')
  diagramCache.set(diagram,xml)
  return xml
}

function diagramUrl(diagram){
  return 'data:image/svg+xml;charset=utf-8,'+encodeURIComponent(diagramSvg(diagram))
}
