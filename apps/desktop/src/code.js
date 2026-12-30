'use strict'

const codeBridge={
  async postMessage(request){
    try{return await services.codeLink({request})}
    catch(error){throw new Error(error.message||String(error))}
  }
}
let preferredCodePlatform=-1
let codeRead=0

function codePlatform(plan){
  if(platform>=0)return platform
  const options=visiblePlatforms(currentNode()).filter(i=>plan.targets.includes(i))
  if(options.includes(preferredCodePlatform))return preferredCodePlatform
  return options.find(i=>targets(currentNode()).includes(i))??options[0]??targets(currentNode())[0]
}

function codeHeader(plan,target){
  const options=visiblePlatforms(currentNode()).filter(i=>plan.targets.includes(i))
  const picker=options.length>1
    ?`<select aria-label="${tr('代码平台')}" id="codePlatform">${options.map(i=>
      `<option value="${i}" ${target===i?'selected':''}>${platformName(i)}</option>`).join('')}</select>`
    :`<h3>${platformName(target)}</h3>`
  return `<div class="between code-head">${picker}
    ${codeBridge?button('bindCode',icon('Link2',15)+tr('关联文件'),'btn',String(target),tr('关联本地源文件并保存只读快照')):''}</div>`
}

function codeFiles(plan,target){
  const links=(plan.codeLinks||[]).filter(link=>link.platform===target)
  return links.map(link=>`<section class="box col code-file" data-code-id="${link.id}">
    <div class="row">${icon('FileCode2')}${ell(link.name)}</div>
    <small class="muted">${codeBridge?tr('正在读取关联文件…'):tr('在 DevFlow 桌面应用中打开本机代码')}</small>
  </section>`).join('')
}

function lineRange(start,count){
  return count===1?'L'+start:'L'+start+'–'+(start+count-1)
}

// A zero count in a unified diff denotes an insertion/deletion boundary, not a line.
function parseChanges(patch){
  const changes=[]
  let section
  for(const line of (patch||'').split('\n')){
    const header=line.match(/^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/)
    if(header){
      const oldStart=Number(header[1]),removed=Number(header[2]??1)
      const start=Number(header[3]),added=Number(header[4]??1)
      const before=lineRange(oldStart,removed),after=lineRange(start,added)
      const label=!removed?tr('新增 ')+after:!added?tr('删除 原 ')+before:tr('修改 ')+after
      section={label,added,removed,lines:[],oldLine:oldStart,newLine:start}
      if(removed&&added&&before!==after)section.before=tr('原 ')+before
      changes.push(section)
    }else if(section&&section.lines.length<200){
      if(line.startsWith('-'))section.lines.push({number:section.oldLine++,text:line.slice(1),kind:'removed'})
      if(line.startsWith('+'))section.lines.push({number:section.newLine++,text:line.slice(1),kind:'added'})
    }
  }
  return changes
}

function parseMarks(value){
  if(!value.trim())return []
  const ranges=value.split(/[,，、]/).map(part=>{
    const match=part.trim().match(/^L?([1-9]\d{0,8})(?:\s*[-–]\s*L?([1-9]\d{0,8}))?$/i)
    if(!match)return null
    const start=Number(match[1]),end=Number(match[2]??match[1])
    return start<=end?{start,end}:null
  })
  if(ranges.includes(null))return null
  ranges.sort((a,b)=>a.start-b.start)
  const merged=[]
  for(const range of ranges){
    const last=merged.at(-1)
    if(last&&range.start<=last.end+1)last.end=Math.max(last.end,range.end)
    else merged.push(range)
  }
  return merged
}

function fileLines(info){
  if(info.content==null||!info.content.length)return []
  return info.content.replace(/\r?\n$/,'').split(/\r?\n/)
}

function markCode(link,info){
  const total=fileLines(info).length
  const hint=info.content!=null?tr('快照共 ')+total+tr(' 行。'):''
  dialog(tr('标注关键行'),`<p class="note">${escapeHTML(link.name)} · ${hint}${tr('可输入多段行号，清空后恢复自动识别。')}</p>
    ${field(tr('快照行号'),textInput('lines',link.marks||'',tr('例如 12-18, 25, 31-36')).replace('required',''))}`,tr('保存标注'),fields=>{
    const marks=fields.get('lines').trim()
    const ranges=parseMarks(marks)
    if(!ranges)return fail(tr('请输入从 1 开始的行号或连续范围，如 12-18, 25'))
    if(info.content!=null&&ranges.some(r=>r.end>total))return fail(tr('行号超出快照范围，共 ')+total+tr(' 行'))
    checkpoint()
    link.marks=marks
    finish(marks?tr('已保存关键行'):tr('已恢复自动识别'))
  })
}

function changeBlocks(link,info){
  const ranges=parseMarks(link.marks||'')
  if(!ranges?.length)return parseChanges(info.patch)
  const text=fileLines(info)
  return ranges.map(({start,end})=>({
    label:tr('标注 ')+lineRange(start,end-start+1),
    length:end-start+1,
    lines:text.slice(start-1,Math.min(end,start+199)).map((text,i)=>({number:start+i,text,kind:'marked'}))
  }))
}

function changePreview(block){
  const rows=block.lines.map(({number,text,kind})=>{
    const sign=kind==='added'?'+':kind==='removed'?'−':''
    return `<span class="${kind}"><i>${number} ${sign}</i>${escapeHTML(text)}</span>`
  })
  if(!rows.length)return ''
  const more=(block.length??(block.added+block.removed))>rows.length
  return `<pre class="code-diff">${rows.join('')}</pre>${more?`<small class="muted">${tr('此段预览前 200 行')}</small>`:''}`
}

function changePanel(link,info,blocks){
  const total=blocks.reduce((n,b)=>n+(b.added||0),0)
  const removed=blocks.reduce((n,b)=>n+(b.removed||0),0)
  const summary=link.marks?tr('手动标注'):info.base?tr('对比')+tr(info.base):tr('缺少对比基线')
  const stats=blocks.length&&!link.marks?`<b class="green">+${total}</b> <b class="danger">−${removed}</b>`:''
  const changes=blocks.map(block=>`<section>
      <div class="change-range">${block.label}${block.before?' · '+block.before:''}</div>
      ${changePreview(block)}
    </section>`).join('')
  const preview=blocks.length?'':fileLines(info).slice(0,8).join('\n')
  return `<div class="code-changes col">
    <div class="between"><h3>${tr('关键改动')}</h3>${button('markLines',icon('FilePenLine',13)+tr('标注行号'),'link',link.id)}</div>
    <div class="between small muted"><span>${escapeHTML(summary)}</span><span>${stats}</span></div>
    ${blocks.length?`<div class="change-preview col">${changes}</div>`:
      `<small class="muted">${info.base?tr('文件内容一致，可手动标注关键行。'):tr('可手动标注关键行，或在修改后更新快照。')}</small>
       ${preview?`<pre>${escapeHTML(preview)}</pre>`:''}`}
    </div>`
}

function fileCard(link,info,blocks,deleted){
  const snapshotOnly=info.missing&&!info.missingSnapshot
  const title=snapshotOnly?tr('打开只读快照'):info.internalPreview?tr('在 DevFlow 中预览文本'):info.app?tr('使用 {0} 打开当前代码',info.app):tr('用系统默认应用打开当前代码')
  const name=icon('FileCode2',16)+ell(info.name)
  const unavailable=info.missing&&info.missingSnapshot
  let description=`<small class="muted">${escapeHTML(info.internalPreview?tr('在 DevFlow 中预览文本'):info.app?tr('默认应用 · ')+info.app:tr('使用系统默认应用'))}</small>`
  if(info.missing)description=deleted&&snapshotOnly
    ?`<small class="muted">${tr('文件已删除，可查看删除前的快照。')}</small>`
    :`<small class="danger">${tr('当前文件已删除、移动或无法读取。')}</small>`
  return `<div class="between">
      ${unavailable?name:button(snapshotOnly?'openSnapshot':'openSource',name,'code-name',link.id,title)}
      ${actionIcon('unlinkCode','X',tr('解除关联'),link.id,15)}
    </div>
    ${description}
    ${unavailable?'':`<div class="code-actions">
      ${info.missing?'':button('openSource',tr('打开当前代码'),'btn solid',link.id,title)}
      ${info.missingSnapshot?'':button('openSnapshot',icon('History',14)+tr('只读快照'),'btn',link.id,tr('打开关联时的只读副本'))}
    </div>`}
      ${info.missingSnapshot?`<small class="danger">${tr('快照不可用')}</small>`:changePanel(link,info,blocks)}
    <div class="between">
      ${button('codePaths',icon('Link2',14)+(info.linkKind==='direct'?tr('文件路径'):tr('软链接')),'link',link.id)}
      ${!info.missing&&!info.missingSnapshot?button('refreshCode',icon('RotateCcw',13)+tr('更新快照'),'link',link.id,tr('保存当前文件并与上次快照对比')):''}
    </div>`
}

function reportName(path){
  return path.split(/[\\/]/).pop()
}

function reportedFile(files,source){
  if(!source)return
  const windows=/^(?:[A-Za-z]:[\\/]|\\\\|\/\/)/.test(source)
  const normalize=path=>windows
    ?path.replaceAll('\\','/').replace(/^\/\/\?\/UNC\//i,'//').replace(/^\/\/\?\//,'').toLowerCase()
    :path
  const absolute=normalize(source)
  const matches=files.filter(file=>{
    const path=normalize(file.path).replace(/^(\.\/)+/,'')
    if(path.startsWith('/')||windows&&/^[a-z]:\//.test(path))return absolute===path
    if(typeof file.repository==='string'&&file.repository){
      return absolute===normalize(file.repository).replace(/\/$/,'')+'/'+path
    }
    return absolute.endsWith('/'+path)
  })
  return matches.length===1?matches[0]:undefined
}

async function loadCodeFile(element,link,run,version){
  const relevant=run&&(!link.reportRun||link.reportRun===run.run)
  try{
    const info=await codeBridge.postMessage({action:'details',id:link.id})
    if(!element.isConnected||version!==codeRead)return
    const file=relevant&&reportedFile(run.result.files,info.source)
    const blocks=changeBlocks(link,info)
    element.innerHTML=fileCard(link,info,blocks,file?.kind==='deleted')
    if(file)return {file,missing:info.missing,missingSnapshot:info.missingSnapshot}
  }catch{
    if(!element.isConnected||version!==codeRead)return
    element.innerHTML=`<div class="row">${icon('FileCode2')}${ell(link.name)}</div>
      <small class="muted">${tr('本机找不到这份关联，请重新选择文件。')}</small>
      ${button('unlinkCode',tr('解除关联'),'link',link.id)}`
    if(relevant){
      const candidates=run.result.files.filter(file=>reportName(file.path)===link.name)
      if(candidates.length===1)return {file:candidates[0],missing:true,missingSnapshot:true}
    }
  }
}

function reportLinkStatus(file,links){
  const matches=links.filter(link=>link?.file===file)
  if(matches.some(link=>!link.missing&&!link.missingSnapshot))return {linked:true}
  if(file.kind==='deleted'&&matches.some(link=>!link.missingSnapshot))return {label:tr('仅快照')}
  if(matches.some(link=>!link.missing))return {label:tr('快照失效'),style:'danger'}
  if(matches.some(link=>!link.missingSnapshot))return {label:tr('源文件失效'),style:'danger'}
  if(matches.length)return {label:tr('关联不可用'),style:'danger'}
  if(file.kind==='deleted')return {label:tr('已删除')}
  if(file.binary||file.symlink)return {label:tr('类型不支持')}
  return {label:tr('待关联'),style:'wait',canBind:true}
}

function prepareCodePane(n){
  $('codePlatform')?.addEventListener('change',event=>{
    preferredCodePlatform=Number(event.target.value)
    inspect()
  })
  if(codeBridge)refreshCodeLinks(n.plans[planIndex(n)])
}

// Returning from the editor or file manager can invalidate a link without changing the workflow.
window.addEventListener('focus',()=>{
  const node=currentNode()
  if(node&&!modal.open&&$('inspector').querySelector('[data-code-id]'))refreshCodeLinks(node.plans[planIndex(node)])
})

async function refreshCodeLinks(plan){
  const version=++codeRead
  const report=$('codeReport')
  const run=runCache.get(report?.dataset.run)
  const elements=$('inspector').querySelectorAll('[data-code-id]')
  const links=await Promise.all(Array.from(elements,element=>{
    const link=plan.codeLinks.find(item=>item.id===element.dataset.codeId)
    return loadCodeFile(element,link,run,version)
  }))
  if(!report?.isConnected||run?.status!=='accepted'||version!==codeRead)return
  const statuses=run.result.files.map(file=>reportLinkStatus(file,links))
  if(run.result.git&&statuses.some(status=>status.canBind)){
    const details=await services.runContext({run:run.run}).catch(()=>null)
    if(!report.isConnected||version!==codeRead)return
    const skipped=new Map()
    for(const update of details?.review?.git||[]){
      for(const file of update.files||[]){
        if(file.linkSkipped)skipped.set(JSON.stringify([file.repository,file.path]),file.linkSkipped)
      }
    }
    run.result.files.forEach((file,index)=>{
      const reason=skipped.get(JSON.stringify([file.repository,file.path]))
      if(reason&&statuses[index].canBind)statuses[index]={label:reason}
    })
  }
  report.innerHTML=reportFiles(run.result.files,run.result.git,statuses)
  if(statuses.some(status=>status.canBind)){
    report.insertAdjacentHTML('beforeend',`<small class="muted">${tr('点击上方「关联文件」补充源文件。')}</small>`)
  }
}

function codePaths(link,info){
  const direct=info.linkKind==='direct'
  const reveal=macDesktop?tr('在 Finder 中显示'):tr('打开所在文件夹')
  const section=(label,path,target,action,missing)=>`<div class="col">
      <div class="between"><h3>${label}</h3>${missing?tag(tr('不可用'),'danger'):button(action,reveal,'link',link.id)}</div>
      ${direct?'':`<span class="small muted">${tr('软链接')}</span><pre>${escapeHTML(path)}</pre>`}
      <span class="small muted">${tr('目标文件')}</span><pre>${escapeHTML(target)}</pre></div>`
  dialog(info.name+(direct?tr(' · 文件路径'):tr(' · 软链接')),
    section(tr('当前工作区'),info.current,info.source,'revealSource',info.missing)+
    section(tr('关联时的只读快照'),info.snapshot,info.archive,'revealSnapshot',info.missingSnapshot),'',null,true)
}

async function codeAction(action,id){
  if(!codeBridge)return toast(tr('请在 DevFlow 桌面应用中打开代码'))
  const n=currentNode(),plan=n.plans[planIndex(n)]
  try{
    if(action==='bindCode'){
      const target=Number(id)
      const reference=await codeBridge.postMessage({action:'bind'})
      if(!reference)return
      if(!active?.nodes.includes(n)||!n.plans.includes(plan))return toast(tr('方案已切换，请重新关联'))
      let marks=''
      const accepted=runCache.get(n.acceptedRuns?.[platformIds()[target]])
      if(accepted?.plan===plan.id&&accepted.workflow===active.id&&accepted.node===n.id){
        const info=await codeBridge.postMessage({action:'details',id:reference.id})
        if(!active?.nodes.includes(n)||!n.plans.includes(plan))return toast(tr('方案已切换，请重新关联'))
        const file=reportedFile(accepted.result?.files||[],info.source)
        if(file?.lines){
          const ranges=parseMarks(file.lines)
          if(ranges?.length&&ranges.every(r=>r.end<=fileLines(info).length))marks=file.lines
        }
      }
      checkpoint()
      plan.codeLinks??=[]
      plan.codeLinks.push({id:reference.id,name:reference.name,platform:target,marks})
      render()
      return toast(await save()?tr('已关联 ')+reference.name+tr('，并保存只读快照'):tr('关联暂存于当前窗口，请导出工作流'))
    }
    const link=plan.codeLinks?.find(item=>item.id===id)
    if(!link)return
    if(action==='refreshCode'){
      const next=await codeBridge.postMessage({action:'refresh',id})
      if(!next)return toast(tr('当前代码与快照一致'))
      if(!active?.nodes.includes(n)||!plan.codeLinks.includes(link)||link.id!==id)return
      checkpoint()
      Object.assign(link,{id:next.id,name:next.name,marks:''})
      render()
      return toast(tr('已对比上次快照，可撤销恢复'))
    }
    if(action==='unlinkCode'){
      checkpoint()
      plan.codeLinks=plan.codeLinks.filter(item=>item!==link)
      render()
      return toast(tr('已解除关联，可撤销恢复'))
    }
    if(action==='codePaths'||action==='markLines'){
      const info=await codeBridge.postMessage({action:'details',id})
      if(action==='markLines')return markCode(link,info)
      return codePaths(link,info)
    }
    const operation=action.startsWith('reveal')?'reveal':'open'
    const kind=action.endsWith('Snapshot')?'snapshot':'current'
    const result=await codeBridge.postMessage({action:operation,id,kind})
    if(typeof result?.content==='string'){
      dialog(link.name+(kind==='snapshot'?tr(' · 只读快照'):tr(' · 当前代码')),'<pre>'+escapeHTML(result.content)+'</pre>','',null,true)
    }
  }catch(error){
    const message=error.message||tr('文件操作失败，请检查关联')
    if(modal.open)fail(message)
    else toast(message)
  }
}

function importedCodeLinks(links,count){
  if(!Array.isArray(links))return
  return links.filter(link=>link&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(link.id)
    &&Number.isInteger(link.platform)&&link.platform>=0&&link.platform<count&&typeof link.name==='string').map(link=>({
      id:link.id,name:link.name.slice(0,255),platform:link.platform,
      marks:typeof link.marks==='string'&&link.marks.length<=72&&parseMarks(link.marks)?link.marks:''
    }))
}
