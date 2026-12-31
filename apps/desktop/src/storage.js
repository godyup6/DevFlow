'use strict'

const storage = {
  noGroup: false,
  revision: 0,
  ready: false,
  busy: false,
  closeRequested: false,
  committed: null,
  latest: null,
  pending: null,
  writing: null,
  error: null
}

// SQLite and the CLI use stable IDs. The canvas works with indices within
// one snapshot, so a deleted draft cannot shift references in older versions.
function hydrateGraph(graph, images) {
  graph.platforms ??= [...legacyPlatforms]
  for (const node of graph.nodes) {
    const positions = new Map(node.plans.map((plan, index) => [plan.id, index]))
    node.live = node.live.map(id => id === null ? null : positions.get(id))
    for (const plan of node.plans) {
      if (plan.base != null) plan.base = positions.get(plan.base)
      if (Number.isInteger(plan.screenshot)) plan.screenshot = images[plan.screenshot]
    }
  }
}

async function startStorage() {
  try {
    const state = await services.loadProject()
    if (state && !state.project) {
      storage.noGroup = true
      storage.revision = state.revision
      Object.assign(data, {project:tr('选择项目组'),flows:[],memory:[]})
    } else if (state) {
      loadState(state)
    } else {
      const first = workflow(tr('新工作流'), 0)
      Object.assign(data, {project:tr('我的项目'),flows:[first],current:first.id,selection:null,memory:[]})
    }
    active = data.flows.find(flow => flow.id === data.current && !flow.archivedAt)
      ?? data.flows.find(flow => !flow.parent && !flow.archivedAt) ?? null
    selected = active && active.id === data.current ? data.selection ?? null : active?.nodes[0]?.id ?? null
    data.current = active?.id ?? null
    const nodeIds = new Set(data.flows.flatMap(flow => flow.nodes.map(node => node.id)))
    for (const id of data.expandedPlans || []) if (nodeIds.has(id)) expandedPlans.add(id)
    const panels = data.panels || {}
    if (typeof panels.hiddenSide === 'boolean') hiddenSide = panels.hiddenSide
    if (typeof panels.hiddenInfo === 'boolean') hiddenInfo = compact() || panels.hiddenInfo
    if (typeof panels.mapPreference === 'boolean') mapPreference = panels.mapPreference
    collapsed = new Set(panels.collapsedCategories ?? originalCategories
      .filter((_, i) => panels.collapsed?.[i] === true).map(category => category.id))
    if (active?.parent && !Array.isArray(panels.expandedWorkflows)) revealWorkflow(active)
    if ([0,1,2].includes(panels.tab)) tab = panels.tab
    if (!agents.includes(projectConfig.defaultAgent)) agents.push(projectConfig.defaultAgent)
    restoreProjectView()
    if (currentNode()) {
      const index = data.focusedPlan ? currentNode().plans.findIndex(p => p.id === data.focusedPlan) : data.focused
      if (visiblePlans(currentNode()).some(p => p.index === index)) focused = index
    }
    await services.onMenu(action => {
      if (!storage.ready || storage.busy || modal.open) return
      if (action === 'new') setup(true)
      if (action === 'snapshot' && active) snapshots()
    })
    await syncRuns()
    storage.ready = true
    render(!storage.restoredView)
    $('sidebar').querySelector('.nav.active')?.scrollIntoView({block:'nearest'})
    window.addEventListener('focus', pollRuns)
    setInterval(pollRuns, 2000)
    setInterval(pollSessionRequests, 2200)
    window.addEventListener('focus',pollSessionRequests)
    pollSessionRequests()
    if (macDesktop) {
      window.devflowRecovered = pollRuns
      window.devflowOpenActivity()
    } else {
      recoverRuns(true)
      setInterval(()=>recoverRuns(false),30000)
    }
    window.addEventListener('focus', checkRevision)
    setInterval(checkRevision, 4000)
  } catch (error) {
    storage.ready = false
    app.inert = true
    const message = document.createElement('p')
    message.textContent = tr('项目读取失败。') + (error.message || error)
    const retry = document.createElement('button')
    retry.className = 'btn solid'
    retry.textContent = tr('重新载入')
    retry.onclick = () => location.reload()
    modal.replaceChildren(message, retry)
    modal.addEventListener('cancel', event => event.preventDefault())
    modal.showModal()
  }
}

function saveStatus() {
  const el = $('saved')
  if (!el) return
  if (storage.error) {
    el.innerHTML = button('storageError', tr('保存失败'), 'danger')
    el.title = storage.error.message
  } else {
    el.innerHTML = storage.writing
      ? `<span>${tr('保存中…')}</span>`
      : icon('CloudCheck',16)+`<span>${tr('已保存')}</span>`
    el.title = tr('本机数据库 · 修订 ') + storage.revision
  }
}

function loadState(state) {
  storage.revision = state.revision
  restoreReplies(state.replies)
  projectConfig = state.config
  projectConfig.platforms ??= [...legacyPlatforms]
  const {images, theme, ...project} = state.project
  // Migrate the selected group's legacy preference once, never on a canvas refresh.
  if (!storage.ready && !hasSavedAppearance) setAppearance(theme)
  for (const flow of project.flows) {
    hydrateGraph(flow, images)
    for (const snapshot of flow.snapshots) {
      hydrateGraph(snapshot.body, images)
      for (const child of snapshot.subflows || []) hydrateGraph(child, images)
    }
  }
  Object.assign(data, project)
  if (!storage.ready && Array.isArray(project.panels?.expandedWorkflows)) {
    for (const id of project.panels.expandedWorkflows) expandedWorkflows.add(id)
  }
  if (expandedWorkflows.size) {
    const workflowIds = new Set(project.flows.map(flow => flow.id))
    for (const id of expandedWorkflows) if (!workflowIds.has(id)) expandedWorkflows.delete(id)
  }
  restoreSessionRequests(state.sessionRequests||[])
  storage.committed = storage.latest = canvasState(data, null)
}

// Keep screenshots out of the JSON comparison on each pointer/selection change.
// The image table belongs to this draft, independently of snapshots and other flows.
function serializeDraft(flow) {
  const {snapshots, mainAgent, arranged, ...graph} = flow
  const images = []
  graph.nodes = flow.nodes.map(({x,y,group,cardWidth,cardHeight,expandedWidth,expandedHeight,...node}) => {
    const planId = index => index == null ? null : node.plans[index].id
    node.live = node.live.map(planId)
    node.plans = node.plans.map(plan => {
      const entry = {...plan}
      if (entry.base != null) entry.base = planId(entry.base)
      if (entry.screenshot) {
        let index = images.indexOf(entry.screenshot)
        if (index < 0) index = images.push(entry.screenshot) - 1
        entry.screenshot = index
      }
      return entry
    })
    return node
  })
  return {graph:JSON.stringify(graph), images}
}

function canvasState(project, previous) {
  const {current,selection,focused,focusedPlan,expandedPlans,composerAgent,composerAgents,panels} = project
  const preferences = {current,selection,focused,focusedPlan,expandedPlans,composerAgent,composerAgents,panels}
  const layouts = Object.create(null)
  const drafts = new Map()
  for (const flow of project.flows) {
    const nodes = Object.create(null)
    for (const {id,x,y,group,cardWidth,cardHeight,expandedWidth,expandedHeight} of flow.nodes) {
      nodes[id] = {x,y,group,cardWidth,cardHeight,expandedWidth,expandedHeight}
    }
    layouts[flow.id] = {nodes,arranged:flow.arranged}
    const cached = previous?.drafts.get(flow.id)
    const draft = cached && flow !== active ? cached : serializeDraft(flow)
    drafts.set(flow.id, draft)
  }
  return {view:JSON.stringify({preferences,layouts}), drafts, memory:JSON.stringify(project.memory)}
}

function sameDraft(current, previous) {
  return current === previous || (previous && current.graph === previous.graph &&
    current.images.length === previous.images.length &&
    current.images.every((image, i) => image === previous.images[i]))
}

// Keep the latest requested state even when the user undoes a change in flight.
async function drainSaves() {
  while (storage.pending) {
    const next = storage.pending
    storage.pending = null
    const previous = storage.committed
    if (!previous) {
      storage.revision = await services.saveProject({revision:storage.revision, document:next.initial})
      data.groupId = (await services.projectGroups()).currentId
      delete next.initial
    } else {
      const drafts = []
      for (const [id, draft] of next.drafts) {
        if (!sameDraft(draft, previous.drafts.get(id))) {
          drafts.push({graph:JSON.parse(draft.graph),images:draft.images})
        }
      }
      if (drafts.length || previous.memory !== next.memory) {
        const update = {groupId:data.groupId, drafts, view:JSON.parse(next.view)}
        if (previous.memory !== next.memory) update.memory = JSON.parse(next.memory)
        storage.revision = await services.saveDrafts({revision:storage.revision, update})
      } else if (previous.view !== next.view) {
        await services.saveView({groupId:data.groupId, view:JSON.parse(next.view)})
      }
    }
    storage.committed = next
  }
}

function persist(project) {
  const next = canvasState(project, storage.latest)
  if (!storage.committed) next.initial = storedProject(project)
  storage.latest = storage.pending = next
  if (!storage.writing) {
    storage.error = null
    storage.writing = (async () => {
      try {
        do {
          await drainSaves()
        } while (storage.pending)
        return true
      } catch (error) {
        storage.error = error
        toast(error.message || tr('保存失败，请检查本机存储空间'))
        return false
      } finally {
        storage.writing = null
        saveStatus()
      }
    })()
    saveStatus()
  }
  return storage.writing
}

async function refreshProject(result, undoable = false) {
  const state = await services.loadProject()
  if (state?.revision !== result.revision || state.project?.groupId !== data.groupId) {
    location.reload()
    return false
  }
  if (undoable) checkpoint()
  const id = active?.id
  if (result.changes?.some(change => change.entity === 'workflow' && change.action === 'remove')) {
    // Deleting a workflow also removes its events, so SQLite can reuse sequence numbers.
    runSequence = null
    runCache.clear()
    openRuns.clear()
    latestRuns.clear()
  }
  loadState(state)
  active = data.flows.find(flow => flow.id === id) ?? null
  await syncRuns()
  return true
}

function applyEdit(edit, onSuccess, undoable = false) {
  return locked(async () => {
    const form = modal.open && modal.querySelector('form')
    const change = edit.Modify?.change
    let request = {revision:storage.revision, requestId:uid(), edit}
    if (change?.UpdateNode || change?.Workflow || edit.Agent?.config) {
      const pending = form?.pendingEdit
      if (pending && JSON.stringify(pending.edit) === JSON.stringify(edit)) {
        request = pending
      } else {
        form?.resetPreview?.()
        const preview = await services.editWorkflow({...request, preview:true})
        if (!preview.changes.length) return onSuccess(preview)
        if (taskImpact(preview).length) {
          if (form) return confirmTaskEdit(form, request, preview)
          const impact = taskImpact(preview).map(line => '<p>'+escapeHTML(line)+'</p>').join('')
          dialog(tr('确认重命名'), `<p>${tr('新的节点名称')}　`+escapeHTML(change.UpdateNode.fields.name)+'</p><div class="task-impact">'+impact+'</div>',
            tr('确认影响并保存'), () => applyEdit(edit, onSuccess, undoable))
          modal.querySelector('form').pendingEdit = {...request, confirmation:preview.confirmation}
          return
        }
        request.confirmation = preview.confirmation
      }
    }
    let result
    try {
      result = await services.editWorkflow(request)
    } catch (error) {
      form?.resetPreview?.()
      throw error
    }
    if (result.changes.length === 0 || await refreshProject(result, undoable)) onSuccess(result)
  })
}

function modifyWorkflow(change, onSuccess) {
  return applyEdit({Modify:{workflow:active.id, change}}, onSuccess, true)
}

async function locked(operation) {
  if (storage.busy) return
  storage.busy = true
  app.inert = true
  const form = modal.querySelector('form')
  if (form) form.inert = true
  try {
    if (!await save()) throw storage.error
    await operation()
  } catch (error) {
    if (error.code === 'conflict') {
      storage.error = error
      saveStatus()
    }
    if (modal.open) fail(error.message || String(error))
    else toast(error.message || String(error))
  } finally {
    app.inert = false
    if (form) form.inert = false
    storage.busy = false
    if (storage.closeRequested) {
      const quit = storage.closeRequested === 'quit'
      storage.closeRequested = false
      window.devflowClose(quit)
    }
  }
}

function showSaveError() {
  if (!storage.error) return
  const conflict = storage.error.code === 'conflict'
  dialog(tr('本机存档'), '<p>'+escapeHTML(storage.error.message)+'</p>' +
    `<p class="note">${tr('可先导出当前窗口的完整工程。重新载入会丢弃尚未保存的修改。')}</p>` +
    button('backupProject', tr('导出完整工程'), 'btn'),
    conflict ? tr('丢弃修改并重新载入') : tr('重试保存'), async () => {
      if (conflict) return location.reload()
      if (await save()) modal.close()
      else fail(storage.error.message)
    })
}

async function checkRevision() {
  const idle = () => storage.ready && !openingActivity && !storage.busy && !storage.writing && !storage.error &&
    !modal.open && projectPicker.hidden && !drag && !editingField && !promptField.value && !composerBusy() &&
    !document.activeElement?.matches('input,textarea,select,[contenteditable]')
  if (!idle()) return
  const previous = storage.revision
  try {
    const latest = await services.projectRevision()
    if (latest > previous && previous === storage.revision && idle()) location.reload()
  } catch (error) {
    toast(error.message || tr('读取修订失败'))
  }
}

let openingActivity = false
window.devflowOpenActivity = async () => {
  if (!storage.ready || openingActivity) return
  openingActivity = true
  try {
    const saved = sessionStorage.getItem('devflow.activity')
    sessionStorage.removeItem('devflow.activity')
    const target = await services.takeActivityTarget() || (saved && JSON.parse(saved))
    if (!target) return
    if (storage.busy || storage.error || drag || editingField || composerBusy() || (modal.open && !$('run-detail'))) {
      return toast(tr('请先完成当前操作，再从菜单栏打开任务'))
    }
    if (modal.open) modal.close()
    if (storage.writing && !await storage.writing) return showSaveError()
    if (await services.projectRevision() !== storage.revision) {
      sessionStorage.setItem('devflow.activity', JSON.stringify(target))
      sessionStorage.setItem('devflow.prompts.' + data.groupId, JSON.stringify([...promptDrafts]))
      storage.ready = false
      location.reload()
      return
    }
    if (target.group !== data.groupId) {
      return changeProject({action:'switch', id:target.group}, target)
    }
    const flow = data.flows.find(item => item.id === target.workflow && !item.archivedAt)
    if (!flow) return toast(tr('该工作流已归档或移除'))
    await syncRuns()
    switchFlow(flow)
    if (target.node && getNode(target.node)) {
      chooseNode(target.node)
      revealNode(target.node)
    }
    if (target.coordination) return showSwarm()
    if (target.approvals) return showAssistance(target.workflow)
    if (target.run) openSwarmRun(target.run)
  } catch (error) {
    toast(error.message || tr('打开工作流失败'))
  } finally {
    openingActivity = false
  }
}

window.devflowClose = async (quit = false) => {
  if (!storage.ready) return services.closeDesktop({quit})
  if (storage.busy) {
    if (storage.closeRequested !== 'quit') storage.closeRequested = quit ? 'quit' : 'hide'
    return
  }
  if (!storage.error) await locked(async () => services.closeDesktop({quit}))
  if (storage.error) {
    if (macDesktop) await services.showDesktop()
    showSaveError()
  }
}
