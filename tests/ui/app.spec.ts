import { test,expect } from '@playwright/test';
import { readFileSync,mkdirSync,writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
test.beforeEach(async({page})=>{
  await page.goto('/');
  await page.getByLabel('管理员密码').fill(readFileSync('.pqs-test/password','utf8'));
  await page.getByRole('button',{name:'登录',exact:true}).click();
  await expect(page.getByRole('navigation',{name:'主导航'})).toBeVisible();
});
test('imports real project and preserves manual settings',async({page})=>{
  const path=resolve('.pqs-test/ui-project');mkdirSync(path,{recursive:true});writeFileSync(path+'/index.php','<?php echo "UI fixture";');
  const existing=await (await page.request.get('/api/projects')).json();
  for(const p of existing) if(p.path===path) await page.request.delete(`/api/projects/${p.id}`);
  await page.getByRole('button',{name:'导入项目',exact:true}).first().click();
  await page.getByLabel('服务器项目目录').fill(path);
  await page.getByRole('button',{name:'检测项目',exact:true}).click();
  const dialog=page.getByRole('dialog');await expect(dialog.getByRole('heading',{name:'项目设置'})).toBeVisible();
  await dialog.getByLabel('项目名称', {exact:true}).fill('UI 自动化项目');
  await dialog.getByRole('button',{name:'运行环境',exact:true}).click();
  await dialog.getByRole('combobox',{name:'PHP 版本',exact:true}).selectOption('8.4');
  await dialog.getByRole('button',{name:'保存设置',exact:true}).click();
  await expect(page.getByRole('button',{name:'UI 自动化项目',exact:true})).toBeVisible();
  await page.screenshot({path:'docs/screenshots/projects.png',fullPage:true});
});
test('runtime catalog covers historical branches and MySQL versions',async({page})=>{
  await page.getByRole('navigation').getByRole('button',{name:'运行环境',exact:true}).click();
  await expect(page.locator('.version-number').filter({hasText:'PHP 5.6'})).toBeVisible();
  await page.getByRole('button',{name:'MySQL',exact:true}).click();
  await expect(page.locator('.version-number').filter({hasText:'MySQL 5.7'})).toBeVisible();
});
test('existing reactive project opens settings and startup confirmation',async({page})=>{
  await page.getByRole('button',{name:'UI 自动化项目',exact:true}).click();
  await expect(page.getByRole('dialog').getByLabel('项目名称',{exact:true})).toHaveValue('UI 自动化项目');
  await page.getByRole('button',{name:'关闭对话框',exact:true}).click();
  await page.locator('.project-row').filter({hasText:'UI 自动化项目'}).getByRole('button',{name:'启动',exact:true}).click();
  await expect(page.getByRole('heading',{name:'确认环境与启动方案',exact:true})).toBeVisible();
  await expect(page.getByRole('button',{name:/确认.*启动/})).toBeVisible();
  await page.screenshot({path:'docs/screenshots/startup-plan.png',fullPage:true});
});
test('creates and pauses a persistent scheduled job',async({page})=>{
  await page.getByRole('navigation').getByRole('button',{name:'计划任务',exact:true}).click();
  await page.getByRole('button',{name:'新建任务',exact:true}).first().click();
  const dialog=page.getByRole('dialog');
  await dialog.getByLabel('任务名称',{exact:true}).fill('每日测试脚本');
  await dialog.getByLabel('项目内脚本路径',{exact:true}).fill('index.php');
  await dialog.getByRole('button',{name:'保存任务',exact:true}).click();
  const row=page.getByRole('row').filter({hasText:'每日测试脚本'}).last();
  await expect(row).toBeVisible();await row.getByRole('button',{name:'暂停任务',exact:true}).click();
  await expect(row.getByRole('button',{name:'启用任务',exact:true})).toBeVisible();
  await page.screenshot({path:'docs/screenshots/scheduled-tasks.png',fullPage:true});
});
test('database and settings pages render without fake data',async({page})=>{
  await page.getByRole('navigation').getByRole('button',{name:'数据库',exact:true}).click();
  await expect(page.getByRole('heading',{name:'数据库',exact:true})).toBeVisible();
  await page.getByRole('navigation').getByRole('button',{name:'设置',exact:true}).click();
  await expect(page.getByText('服务器网页端',{exact:true})).toBeVisible();
  await expect(page.getByText('linux / x64',{exact:true})).not.toBeVisible();
  await page.screenshot({path:'docs/screenshots/settings.png',fullPage:true});
});
