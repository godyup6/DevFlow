'use strict'

function taskDefinitionFields(node){
  return `${field(tr('任务目标'),`<textarea name="goal" rows="2" placeholder="${tr('留空时使用节点名称')}">${escapeHTML(node.goal)}</textarea>`)}
    ${field(tr('需求说明'),`<textarea name="requirements" rows="3" placeholder="${tr('描述预期行为、边界和限制')}">${escapeHTML(node.requirements)}</textarea>`)}
    ${field(tr('参考资料'),`<textarea name="materials" rows="2" placeholder="${tr('每行一条文档、路径或链接')}">${escapeHTML((node.materials||[]).join('\n'))}</textarea>`)}`
}

function taskDefinitionPanel(task,description){
  const frozen=task.revision!=null
  const title=frozen?(task.source==='draft'?tr('草稿 r'):tr('发布 v'))+task.revision+
    (task.planRevision==null?'':tr(' · 方案修订 ')+task.planRevision):tr('任务目标')
  const roles=task.roles||active?.roles||[]
  const platforms=task.platforms||(frozen?legacyPlatforms:platformIds())
  const scope=roles.map((role,index)=>{
    const id=platforms[index]
    return [id,task.targetRoles?.[id]??(task.targetRoles?'跳过':role)]
  })
  if(task.targetRoles?.shared)scope.push(['shared',task.targetRoles.shared])
  else if(!task.targetRoles&&!frozen&&projectConfig.bindings.some(b=>b.platform==='shared'))scope.push(['shared','开发'])
  const ranges=scope.filter(([,role])=>role!=='跳过').map(([id,role])=>
    [id==='shared'?tr('公共工程'):targetName(id),tr(role),...(task.targetDirectories?.[id]||[])].join(' · '))
  const bindings=task.bindings?.map(item=>[targetName(item.platform),tr(item.role),item.directory].join(' · '))
  const policy=task.acceptance
  const checks=task.checks.map(name=>{
    const rule=policy?.rules?.[name]
    return policy?[checkName(name),rule?.required===false?tr('可选'):tr('必选'),evidenceKinds[rule?.evidence||'text']].join(' · '):checkName(name)
  })
  const section=(label,values)=>values?.length?`<h3>${label}</h3><p>${escapeHTML(values.join('\n'))}</p>`:''
  return `<section class="task-definition ${frozen?'box':'sec'}">
    ${header(escapeHTML(title),frozen?'':button('configure',tr('编辑任务'),'link'))}
    <p>${escapeHTML(task.goal?.trim()||task.name)}</p>
    <details ${frozen?'open':''}><summary>${tr('需求与验收 ·')} ${checks.length} ${tr('项')}</summary>
      ${task.requirements?section(tr('需求说明'),[task.requirements]):''}
      ${section(tr('参考资料'),task.materials)}
      ${section(tr('开发范围'),ranges)}
      ${section(tr('本次工程绑定'),bindings)}
      ${description?section(tr('本次实现方案'),[description]):''}
      ${section(tr('验收标准'),checks)}
      <small>${escapeHTML(acceptanceLabel(task))}${policy?.maxRepairs?tr(' · 最多返工 ')+escapeHTML(policy.maxRepairs)+tr(' 次'):''}</small>
    </details></section>`
}

function taskImpact(result){
  const stale=result.staleRuns||[]
  const results=result.affectedResults||[]
  return [
    ...stale.map(id=>tr('运行失效 · ')+id),
    ...results.map(item=>[item.removed?tr('移出开发范围'):tr('需要复验'),item.name,targetName(item.platform),item.run].filter(Boolean).join(' · '))
  ]
}

function confirmTaskEdit(form,request,preview){
  const submit=form.querySelector('[type=submit]')
  const label=submit.textContent
  const warning=document.createElement('div')
  warning.className='box col task-impact'
  warning.setAttribute('role','alert')
  warning.innerHTML=`<h3>${tr('变更影响')}</h3>${taskImpact(preview).map(line=>`<p>${escapeHTML(line)}</p>`).join('')}`
  form.querySelector('#error').before(warning)
  submit.textContent=tr('确认影响并保存')
  form.pendingEdit={...request,confirmation:preview.confirmation}
  const reset=()=>{
    delete form.pendingEdit
    submit.textContent=label
    warning.remove()
    form.removeEventListener('input',reset)
    delete form.resetPreview
  }
  form.resetPreview=reset
  form.addEventListener('input',reset)
  warning.scrollIntoView({block:'nearest'})
}

function canClaimTask(run){
  if(!run||run.workflowPaused||run.phase==='verify'||run.delegation||run.pendingListener||
      run.sourcePolicy==='native-only'||run.execution?.request?.sessionPolicy==='fixed')return false
  const mode=run.execution?.mode
  return mode!=='native'&&(expiredRun(run)||run.status==='queued'&&(!mode||mode==='manual'))
}

function deliveryLinkButton(run){
  if(run.status!=='accepted'||run.result?.git||!run.result?.files?.length)return ''
  const node=getNode(run.node)
  if(node?.acceptedRuns?.[run.platform]!==run.run)return ''
  const plan=node.plans.find(p=>p.id===run.plan)
  const linked=plan?.codeLinks?.filter(link=>link.reportRun===run.run).length||0
  return linked>=run.result.files.length?'':button('linkDelivery',tr('关联交付文件'),'link',run.run)
}

function taskActions(run){
  if(run.workflow!==active?.id)return []
  if(canClaimTask(run))return [button('takeTask',tr('我来开发'),'link',run.run)]
  if(run.status==='claimed'&&run.agent==='本机开发者'&&!expiredRun(run)){
    return [button('deliverTask',tr('填写交付'),'link',run.run),
      run.workflowPaused?'':button('transferTask',tr('交给 Agent'),'link',run.run),
      button('renewTask',tr('续租'),'link',run.run)]
  }
  return [deliveryLinkButton(run)]
}

const taskOwner=run=>({attempt:run.attempt,generation:run.generation})
const leaseTime=run=>new Date(run.leaseUntil*1000).toLocaleTimeString(appLocale)

async function takeTask(run){
  if(!canClaimTask(run))throw Error(tr('任务分配已变化，请刷新运行记录'))
  const lease=await services.claimTask({requestId:uid(),run:run.run})
  await syncRuns()
  const current=runCache.get(run.run)
  if(current?.attempt!==lease.attempt)throw Error(tr('任务已被其他执行者接手'))
  finish(tr('已领取 ')+runPlatform(run)+' · '+run.nodeName)
  await openDelivery(current,lease.workspaceError||lease.artifactError)
}

const taskUpdate=(run,action)=>services.updateTask({requestId:uid(),run:run.run,owner:taskOwner(run),action})

async function renewTask(run){
  const result=await taskUpdate(run,'heartbeat')
  await syncRuns()
  toast(tr('已续租至 ')+leaseTime(result))
  if(modal.open&&$('run-detail'))await runDetails(runCache.get(run.run),$('run-detail'))
  else inspect()
}

function transferTask(run){
  dialog(tr('交给 Agent · ')+runPlatform(run),`<h3>${escapeHTML(run.nodeName+' · '+run.planTitle)}</h3>
    ${field(tr('已完成的工作'),`<textarea name="summary" rows="3" required placeholder="${tr('说明改动位置、当前进度与验证结果')}"></textarea>`)}
    ${field(tr('下一步'),`<textarea name="next" rows="2" required placeholder="${tr('说明待办与接手注意事项')}"></textarea>`)}
    ${executionFields(run)}
    <p class="note">${tr('接手者将继续本次运行')}${run.instanceId?tr('和当前 Swarm 实例'):''}${tr('。选择手动接手可让外部 Agent 自行领取。')}</p>`,
    tr('确认交接'),form=>{
      const execution=readExecution(form)
      if(!execution)return
      const transfer={owner:taskOwner(run),summary:form.get('summary').trim(),next:form.get('next').trim()}
      locked(async()=>{
        const result=await services.executeAgent({run:run.run,execution,transfer})
        await syncRuns()
        finish(tr('已交接 · ')+(result.execution.reason||executionModes[result.execution.mode]))
        await runDetails(runCache.get(run.run))
      })
    })
}

function addDeliveryFile(){
  const row=document.createElement('div')
  row.className='delivery-file'
  row.innerHTML=`<input name="path" aria-label="${tr('文件路径')}" placeholder="${tr('相对路径或完整路径')}" required>
    <button type="button" class="link">${tr('选取文件')}</button>
    <input name="oldLines" aria-label="${tr('原行号')}" placeholder="${tr('原行 12-14')}">
    <input name="lines" aria-label="${tr('新行号')}" placeholder="${tr('新行 12-18,25')}">
    <button type="button" class="iconbtn" aria-label="${tr('移除文件')}">${icon('X',15)}</button>`
  $('deliveryFiles').append(row)
  const input=row.querySelector('input')
  input.focus()
  row.querySelector('.link').onclick=async()=>{
    try{
      const path=await services.chooseSource()
      if(path)input.value=path
    }catch(error){fail(error.message||tr('选择文件失败'))}
  }
  row.querySelector('.iconbtn').onclick=()=>row.remove()
}

function selfCheckFields(context){
  if(context.reportProtocol.completed!=='checks'){
    return field(tr('自测结果'),`<textarea name="evidence" rows="3" required placeholder="${tr('每行一项，填写测试方法和实际结果')}"></textarea>`)
  }
  const checks=context.taskDefinition.checks.map((name,i)=>{
    if(name==='人工确认')return `<small>${tr('人工确认将在验收时完成')}</small>`
    const rule=context.acceptance.rules?.[name]
    const kind=rule?.evidence||'text'
    return `<section class="box col">
      <div class="between"><h3>${escapeHTML(checkName(name))} · ${rule?.required===false?tr('可选'):tr('必选')}</h3>
        <select name="status${i}" aria-label="${escapeHTML(name)}${tr('结果')}" required>
          <option value="">${tr('选择结果')}</option><option value="passed">${tr('通过')}</option><option value="failed">${tr('失败')}</option><option value="skipped">${tr('跳过')}</option>
        </select></div>
      <textarea name="summary${i}" required rows="2" aria-label="${escapeHTML(name)}${tr('依据')}" placeholder="${tr('填写实际依据或跳过原因')}"></textarea>
      ${kind==='text'?'':field(evidenceKinds[kind],`<textarea name="attachments${i}" rows="2" placeholder="${tr('每行一个附件文件名')}"></textarea>`)}
    </section>`
  })
  const attachments=context.taskDefinition.checks.some(name=>
    name!=='人工确认'&&(context.acceptance.rules?.[name]?.evidence||'text')!=='text')
  return `<h3>${tr('逐项自测')}</h3>${attachments?`<p class="note task-path">${tr('请将附件放入本次验收目录')}<br>${escapeHTML(context.artifactDir)}</p>`:''}${checks.join('')}`
}

function deliveryReport(form,context){
  const status=form.get('status')
  const report={reportVersion:context.reportProtocol.reportVersion,status,summary:form.get('summary').trim()}
  if(status==='failed')return report
  const original=form.getAll('oldLines'),changed=form.getAll('lines')
  report.files=form.getAll('path').map((path,i)=>{
    const file={path:path.trim()}
    if(original[i].trim())file.oldLines=original[i].trim()
    if(changed[i].trim())file.lines=changed[i].trim()
    return file
  })
  if(context.reportProtocol.completed==='checks'){
    report.checks=context.taskDefinition.checks.map((name,i)=>{
      if(name==='人工确认')return {name,status:'skipped',summary:tr('等待人工确认')}
      const check={name,status:form.get('status'+i),summary:form.get('summary'+i).trim()}
      const files=projectLines(form.get('attachments'+i)||'')
      if(files.length)check.files=files
      return check
    })
  }else report.evidence=projectLines(form.get('evidence'))
  return report
}

async function openDelivery(run,warning){
  const context=await services.runContext({run:run.run})
  if(context.status!=='claimed'||context.expired||context.generation!==run.generation)throw Error(tr('领取已失效，请重新查看运行记录'))
  const managed=context.gitManaged
  const unavailable=managed&&context.workspace?.attempt!==run.attempt
  const bindings=managed?context.workspace?.bindings:context.taskDefinition.bindings
  const directories=unavailable?[]:(bindings||[]).filter(b=>b.role==='开发'||b.role==='公共')
  dialog(tr('人工开发 · ')+runPlatform(run),`<h3>${escapeHTML(run.nodeName+' · '+run.planTitle)}</h3>
    ${taskDefinitionPanel(context.taskDefinition,context.description)}
    ${context.handoff?`<section class="box col"><h3>${tr('上次交接')}</h3>${reportBody(context.handoff,run.run)}</section>`:''}
    ${warning||unavailable?`<p class="danger">${escapeHTML(warning||tr('本次隔离目录不可用，请检查运行记录后重新领取'))}</p>`:''}
    ${directories.map(b=>`<p class="task-path">${escapeHTML(tr(b.role))} · ${managed?tr('隔离目录'):tr('工作目录')}　${escapeHTML(b.directory)}</p>`).join('')}
    <small class="muted" id="leaseNotice">${tr('已领取至')} ${leaseTime(run)}${tr('，填写期间自动续租')}</small>
    ${field(tr('执行结果'),`<select name="status">${unavailable?'':`<option value="completed">${tr('提交验收')}</option>`}<option value="failed">${tr('执行失败')}</option></select>`)}
    ${field(tr('交付摘要'),`<textarea name="summary" rows="3" required placeholder="${tr('说明完成内容或失败原因')}"></textarea>`)}
    <div id="deliveryBody" class="stack">
      <div class="between"><h3>${tr('交付文件')}</h3><button id="addFile" type="button" class="link">${icon('Plus',14)}${tr('添加文件')}</button></div>
      <div class="col" id="deliveryFiles"></div>
      <small class="muted">${managed?tr('Git 按隔离目录中的实际差异自动关联代码。'):tr('验收通过后，可在关键代码中关联源文件。删除的行只填原行号。')}</small>
      ${selfCheckFields(context)}
    </div>`,tr('提交结果'),form=>locked(async()=>{
      const receipt=await taskUpdate(run,{submit:deliveryReport(form,context)})
      await syncRuns()
      tab=2
      finish(tr('已提交 · ')+(runNames[receipt.status]||receipt.status))
    }),true)
  const form=modal.querySelector('form')
  $('addFile').onclick=addDeliveryFile
  const toggle=()=>{
    const failed=form.elements.status.value==='failed'
    $('deliveryBody').hidden=failed
    for(const input of $('deliveryBody').querySelectorAll('input,select,textarea'))input.disabled=failed
  }
  form.elements.status.onchange=toggle
  toggle()
  const notice=$('leaseNotice')
  const renew=async()=>{
    if(!modal.open||!form.isConnected)return clearInterval(timer)
    if(storage.busy)return
    try{
      const renewed=await taskUpdate(run,'heartbeat')
      notice.textContent=tr('已续租至 ')+leaseTime(renewed)
    }catch(error){
      notice.textContent=error.message||tr('自动续租失败，请检查运行记录')
    }
  }
  const timer=setInterval(renew,5*60*1000)
  if(run.leaseUntil*1000-Date.now()<6*60*1000)setTimeout(renew,0)
  modal.addEventListener('close',()=>{
    if(!modal.open||!form.isConnected)clearInterval(timer)
  },{once:true})
}

function linkDelivery(run){
  return locked(async()=>{
    const context=await services.runContext({run:run.run})
    const bound=context.taskDefinition.bindings?.some(b=>b.role==='开发'||b.role==='公共')
    const root=bound?null:await services.chooseDirectory()
    if(!bound&&!root)return
    const result=await services.linkDelivery({requestId:uid(),run:run.run,revision:storage.revision,root})
    if(!await refreshProject(result))return
    const summary=tr('已关联 ')+result.linked.length+tr(' 个交付文件')
    finish(summary)
    if(result.skipped.length)dialog(summary,result.skipped.map(file=>
      `<p class="task-path">${escapeHTML(file.path)} · ${escapeHTML(file.reason)}</p>`).join(''))
  })
}
