'use strict'

const originalCategories=[
  {id:'business',name:'业务需求',rule:'按可独立验收的业务方案和用户交互划分任务，明确每项的交付结果与验收条件。'},
  {id:'technical',name:'技术需求',rule:'按架构层、接口和模块依赖划分任务，先明确契约，再安排实现与集成验证。'}
]
const ungrouped={id:'ungrouped',name:'未分组',rule:''}
const categories=()=>projectConfig.workflowCategories??originalCategories
const categoryById=id=>categories().find(category=>category.id===id)??ungrouped
const flowCategoryId=flow=>flow.categoryId??originalCategories[flow.type]?.id
const flowCategory=flow=>categoryById(flowCategoryId(flow))
const defaultCategory=()=>categories()[0]??ungrouped
const splitRule=flow=>flow.splitRule||displayRule(flowCategory(flow))
const expandedWorkflows=new Set()

function categoryName(category){
  if(category===ungrouped)return tr('未分组')
  return originalCategories.some(c=>c.id===category.id&&c.name===category.name)?tr(category.name):category.name
}
function displayRule(category){
  return originalCategories.some(c=>c.id===category.id&&c.rule===category.rule)?tr(category.rule):category.rule
}
function categorySelect(selected,exclude){
  const options=[...categories(),ungrouped].filter(c=>c.id!==exclude)
  return `<select name="categoryId">${options.map(c=>
    `<option value="${escapeHTML(c.id)}" ${c.id===selected?'selected':''}>${escapeHTML(categoryName(c))}</option>`).join('')}</select>`
}
function revealWorkflow(flow){
  const path=flowPath(flow)
  collapsed.delete(flowCategory(path[0]).id)
  for(const parent of path.slice(0,-1))expandedWorkflows.add(parent.id)
}

function categoryList(){
  const groups=new Map(categories().map(category=>[category.id,{category,flows:[]}]))
  const other={category:ungrouped,flows:[]}
  const children=new Map()
  for(const flow of data.flows){
    if(flow.archivedAt)continue
    if(flow.parent){
      const id=flow.parent.workflow
      if(!children.has(id))children.set(id,[])
      children.get(id).push(flow)
      continue
    }
    const group=groups.get(flowCategoryId(flow))??other
    group.flows.push(flow)
  }
  function entry(flow,depth){
    const {id,name}=flow
    const branch=children.get(id)
    const expanded=expandedWorkflows.has(id)
    let toggle=''
    if(branch){
      const label=escapeHTML(expanded?tr('收起「{0}」的子工作流',name):tr('展开「{0}」的子工作流',name))
      toggle=`<button type="button" class="flow-toggle" data-do="toggleFlowTree" data-id="${escapeHTML(id)}"
        aria-expanded="${expanded}" title="${label}" aria-label="${label}">${icon('Workflow',16)}</button>`
    }
    const open=button('openFlow',(branch?'':icon('Workflow',16))+ell(name),'nav',id,name)
    const archive=depth?'':actionIcon('archive','Archive',tr('归档「')+name+tr('」'),id,15)
    const row=`<div class="flow-entry" style="--depth:${depth}">${toggle}${open}${archive}</div>`
    return branch&&expanded?row+branch.map(child=>entry(child,depth+1)).join(''):row
  }
  if(!groups.size||other.flows.length)groups.set(ungrouped.id,other)
  const sections=[...groups.values()].map(({category,flows})=>{
    const {id}=category
    const name=categoryName(category)
    const closed=collapsed.has(id)
    const heading=button('collapse',icon(closed?'ChevronRight':'ChevronDown',13)+ell(name),'category-label grow',id,name)
    const controls=(category===ungrouped?'':actionIcon('editCategory','Settings2',tr('编辑组别'),id,14))+
      actionIcon('create','Plus',tr('新建')+name,id,15)
    const entries=closed?'':flows.map(flow=>entry(flow,0)).join('')
    return `<div class="group row">${heading}${controls}</div>${entries}`
  })
  return sections.join('')+button('newCategory',icon('Plus',14)+tr('添加组别'),'new-category')
}

function saveCategories(changes){
  return locked(async()=>{
    const change={action:'categories',id:data.groupId,changes}
    const result=await services.changeProject({change,requestId:uid(),revision:storage.revision,preview:false})
    if(!await refreshProject(result))return
    for(const id of changes.remove??[]){
      collapsed.delete(id)
      for(const entry of [...undoStack,...redoStack]){
        if(flowCategoryId(entry.body)===id)entry.body.categoryId=changes.moveTo
      }
    }
    if(active)revealWorkflow(active)
    finish(tr('工作流组别已更新'))
  })
}

function editCategory(id){
  const category=categories().find(c=>c.id===id)
  const name=category?categoryName(category):''
  const rule=category?displayRule(category):''
  dialog(category?tr('编辑组别'):tr('添加组别'),`
    ${field(tr('组别名称'),textInput('name',name,tr('例如，缺陷修复')))}
    ${field(tr('任务划分规则'),`<textarea name="rule" required rows="5" maxlength="4000" placeholder="${tr('例如，按复现、根因定位、修复和回归验证划分任务。')}">${escapeHTML(rule)}</textarea>`)}
    <p class="note">${tr('Agent 编排时使用这条规则。工作流可以单独设置规则。')}</p>
    ${category?button('deleteCategory',icon('Trash2',15)+tr('删除组别'),'link danger',id):''}`,
    category?tr('保存设置'):tr('添加组别'),form=>{
      const nextName=form.get('name').trim()
      const nextRule=form.get('rule').trim()
      if(categories().some(c=>c.id!==id&&categoryName(c).toLowerCase()===nextName.toLowerCase())){
        return fail(tr('已有同名组别'))
      }
      const entry={
        id:category?.id??'group-'+uid(),
        name:category&&nextName===name?category.name:nextName,
        rule:category&&nextRule===rule?category.rule:nextRule
      }
      return saveCategories({upsert:[entry]})
    })
}

function deleteCategory(id){
  const category=categoryById(id)
  if(category===ungrouped)return
  const count=data.flows.filter(flow=>flowCategory(flow)===category).length
  dialog(tr('删除组别'),`<p>${escapeHTML(tr('确定删除组别「{0}」？',categoryName(category)))}</p>
    ${count?`<p class="note">${tr('共 {0} 条工作流，包含子工作流和已归档工作流。独立设置的划分规则会保留。',count)}</p>
    ${field(tr('工作流移至'),categorySelect('ungrouped',id))}`:''}`,
    tr('删除组别'),form=>saveCategories({remove:[id],moveTo:form.get('categoryId')||'ungrouped'}))
  modal.querySelector('footer [data-do=close]').focus()
}

function wireSplitRule(){
  const fields=modal.querySelector('form').elements
  const update=()=>{
    const category=categoryById(fields.categoryId.value)
    fields.splitRule.placeholder=displayRule(category)||tr('输入 Agent 划分任务时应遵循的规则')
    if(fields.seed){
      const example=fields.seed.options[2]
      example.disabled=!!fields.splitRule.value.trim()||
        !originalCategories.some(c=>c.id===category.id&&c.rule===category.rule)
      if(example.disabled&&example.selected)fields.seed.value='0'
    }
  }
  fields.categoryId.onchange=update
  fields.splitRule.oninput=update
  update()
}
