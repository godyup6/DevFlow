'use strict'

// Apply the window preference before loading the canvas or waiting for SQLite.
const appearanceKey='devflow.appearance'
const appearances=['自动','浅色','深色']
const themeQuery=matchMedia('(prefers-color-scheme:dark)')
let appAppearance=null
try{appAppearance=sessionStorage.getItem(appearanceKey)}catch{}
if(!appAppearance){
  try{appAppearance=localStorage.getItem(appearanceKey)}catch{}
}
const hasSavedAppearance=appearances.includes(appAppearance)
applyAppearance(appAppearance)

function applyAppearance(value){
  appAppearance=appearances.includes(value)?value:'自动'
  const dark=appAppearance==='深色'||(appAppearance==='自动'&&themeQuery.matches)
  document.documentElement.classList.toggle('dark',dark)
  document.dispatchEvent(new Event('devflow-appearance'))
}
function setAppearance(value){
  applyAppearance(value)
  try{
    localStorage.setItem(appearanceKey,appAppearance)
    sessionStorage.removeItem(appearanceKey)
  }catch{
    try{sessionStorage.setItem(appearanceKey,appAppearance)}catch{}
  }
}
