'use strict'

// The desktop transport lives here. Canvas code uses the same named operations
// regardless of which host provides the implementation.
function createDevFlowService({core, event}) {
  return {
    loadProject: args => core.invoke('load_project', args),
    projectGroups: args => core.invoke('project_groups', args),
    saveProject: args => core.invoke('save_project', args),
    saveView: args => core.invoke('save_view', args),
    saveDrafts: args => core.invoke('save_drafts', args),
    editWorkflow: args => core.invoke('edit_workflow', args),
    sendMessage: args => core.invoke('send_message', args),
    nativeSessions: args => core.invoke('native_sessions', args),
    decideAssistance: args => core.invoke('decide_assistance', args),
    decideAssistanceBatch: args => core.invoke('decide_assistance_batch', args),
    assistanceGrants: args => core.invoke('assistance_grants', args),
    revokeAssistanceGrant: args => core.invoke('revoke_assistance_grant', args),
    sessionRequests: args => core.invoke('session_requests', args),
    dismissSessionPreview: args => core.invoke('dismiss_session_preview', args),
    cancelSession: args => core.invoke('cancel_session', args),
    cancelMessage: args => core.invoke('cancel_message', args),
    openAgentSession: args => core.invoke('open_agent_session', args),
    workflowProposal: args => core.invoke('workflow_proposal', args),
    executionOptions: args => core.invoke('execution_options', args),
    projectRevision: args => core.invoke('project_revision', args),
    closeDesktop: args => core.invoke('close_desktop', args),
    showDesktop: () => core.invoke('show_desktop'),
    takeActivityTarget: () => core.invoke('take_activity_target'),
    statusAppearance: mode => core.invoke('status_appearance', {mode}),
    changeProject: args => core.invoke('change_project', args),
    projectDetails: args => core.invoke('project_details', args),
    scanProjects: args => core.invoke('scan_projects', args),
    chooseDirectory: args => core.invoke('choose_directory', args),
    runUpdates: args => core.invoke('run_updates', args),
    recoverRuns: args => core.invoke('recover_runs', args),
    startRuns: args => core.invoke('start_runs', args),
    swarmStatus: args => core.invoke('swarm_status', args),
    retryCoordination: args => core.invoke('retry_coordination', args),
    controlSwarm: args => core.invoke('control_swarm', args),
    retryRun: ({mainSession,instruction,...args}) => core.invoke('retry_run', {
      ...args,instruction:mainSession?{text:instruction,mainSession}:instruction
    }),
    notifyReview: args => core.invoke('notify_review', args),
    unblockRun: args => core.invoke('unblock_run', args),
    respondSwarm: args => core.invoke('respond_swarm', args),
    gitCommit: args => core.invoke('git_commit', args),
    worktreeStorage: (apply=[]) => core.invoke('worktree_storage', {apply}),
    restoreWorktree: run => core.invoke('restore_worktree', {run}),
    runArtifact: args => core.invoke('run_artifact', args),
    runEvents: args => core.invoke('run_events', args),
    runContext: args => core.invoke('run_context', args),
    claimTask: args => core.invoke('claim_task', args),
    updateTask: args => core.invoke('update_task', args),
    chooseSource: () => core.invoke('choose_source'),
    linkDelivery: args => core.invoke('link_delivery', args),
    openRunSession: args => core.invoke('open_run_session', args),
    cancelRun: args => core.invoke('cancel_run', args),
    reviewRun: args => core.invoke('review_run', args),
    rollbackPlan: args => core.invoke('rollback_plan', args),
    codeLink: args => core.invoke('code_link', args),
    exportFile: args => core.invoke('export_file', args),
    publishWorkflow: args => core.invoke('publish_workflow', args),
    detectAgents: args => core.invoke('detect_agents', args),
    executeAgent: args => core.invoke('execute_agent', args),
    onMenu: handler => event.listen('devflow-menu', ({payload}) => handler(payload))
  }
}

const services = createDevFlowService(window.__TAURI__)

const macDesktop = navigator.platform.startsWith('Mac')
document.documentElement.classList.toggle('mac-desktop', macDesktop)
if(macDesktop){
  const syncAppearance = () => services.statusAppearance(appearances.indexOf(appAppearance))
  document.addEventListener('devflow-appearance', syncAppearance)
  syncAppearance()
}

function shortcut(key, shift = false) {
  return macDesktop ? (shift ? '⇧⌘' : '⌘') + key : (shift ? 'Ctrl+Shift+' : 'Ctrl+') + key
}
function syncLanguage() {
  document.getElementById('applyPrompt').title = tr('应用修改 ') + shortcut(macDesktop ? '↵' : 'Enter')
  window.__TAURI__.core.invoke('set_language', {locale: appLocale}).catch(console.error)
}
document.addEventListener('devflow-language', syncLanguage)
syncLanguage()
