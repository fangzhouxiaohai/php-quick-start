import { test,expect } from '@playwright/test';
import { mkdirSync,readFileSync,writeFileSync,existsSync } from 'node:fs';
import { resolve } from 'node:path';
import { createServer } from 'node:net';
test.beforeEach(async({page})=>{await page.goto('/');await page.getByLabel('管理员密码').fill(readFileSync('.pqs-test/password','utf8'));await page.getByRole('button',{name:'登录',exact:true}).click();await expect(page.getByRole('navigation')).toBeVisible();});
async function pureProject(page:any,suffix:string){
  const path=resolve('.pqs-test/auto-browser-'+suffix);mkdirSync(path,{recursive:true});writeFileSync(path+'/index.php',"<?php usleep(1500000); echo 'AUTO_BROWSER_PHP';");
  for(const project of await (await page.request.get('/api/projects')).json())if(project.path===path){await page.request.post(`/api/projects/${project.id}/stop`,{data:{}});await page.request.delete(`/api/projects/${project.id}`);}
  const p=await (await page.request.post('/api/projects/import',{data:{path}})).json();p.name='自动打开验收 '+suffix;p.ssl=false;
  return await (await page.request.put('/api/projects/'+p.id,{data:p})).json();
}
test('pure PHP automatically opens its page after a background start exactly once',async({page,context})=>{
  const p=await pureProject(page,'pure');
  const row=page.locator('.project-row').filter({hasText:p.name});await row.getByRole('button',{name:'启动',exact:true}).click();
  const popup=page.waitForEvent('popup');await page.getByRole('button',{name:/确认.*启动/}).click();const preview=await popup;
  await page.getByRole('button',{name:'后台运行',exact:true}).click();
  await expect(preview).toHaveURL(`http://127.0.0.1:${p.port}/`,{timeout:18000});await expect(preview.getByText('AUTO_BROWSER_PHP',{exact:true})).toBeVisible();
  await page.waitForTimeout(1800);expect(context.pages().filter(tab=>tab.url()===preview.url())).toHaveLength(1);
  await preview.close();await page.request.post(`/api/projects/${p.id}/stop`,{data:{}});await page.request.delete(`/api/projects/${p.id}`);
});
test('separated workspace automatically opens the frontend instead of the PHP backend',async({page})=>{
  test.setTimeout(45000);test.skip(!existsSync('.pqs-test/workspace-under-test.json'),'Requires real workspace');const fixture=JSON.parse(readFileSync('.pqs-test/workspace-under-test.json','utf8'));
  await page.request.post(`/api/projects/${fixture.id}/stop`,{data:{}});
  const row=page.locator('.project-row').filter({hasText:'RuoYi 前后端集成验收'});await row.getByRole('button',{name:'启动',exact:true}).click();
  const popup=page.waitForEvent('popup');await page.getByRole('button',{name:/确认.*启动/}).click();const preview=await popup;
  await page.getByRole('button',{name:'后台运行',exact:true}).click();await expect(preview).toHaveURL(new RegExp(`127\\.0\\.0\\.1:${fixture.frontend_port}/`),{timeout:30000});await expect(preview.getByPlaceholder('账号',{exact:true})).toBeVisible();
  expect(new URL(preview.url()).port).not.toBe(String(fixture.backend_port));await preview.close();await page.request.post(`/api/projects/${fixture.id}/stop`,{data:{}});
});
test('failed startup closes the reserved preview and never opens a result page',async({page})=>{
  const p=await pureProject(page,'failure');const row=page.locator('.project-row').filter({hasText:p.name});await row.getByRole('button',{name:'启动',exact:true}).click();
  const blocker=createServer();await new Promise<void>(resolve=>blocker.listen(p.port,'127.0.0.1',resolve));
  try{const popup=page.waitForEvent('popup');await page.getByRole('button',{name:/确认.*启动/}).click();const preview=await popup;await expect.poll(()=>preview.isClosed()).toBeTruthy();await expect(page.getByText(/端口 .* 已被占用/)).toBeVisible();}
  finally{await new Promise<void>(resolve=>blocker.close(()=>resolve()));await page.request.delete(`/api/projects/${p.id}`);}
});
