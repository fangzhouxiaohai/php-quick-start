import { test,expect } from '@playwright/test';
import { readFileSync,mkdirSync,writeFileSync,existsSync } from 'node:fs';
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
test('missing project dependencies open the installation confirmation',async({page})=>{
  await page.getByRole('button',{name:'UI 自动化项目',exact:true}).click();
  await expect(page.getByRole('dialog').getByLabel('项目名称',{exact:true})).toHaveValue('UI 自动化项目');
  await page.getByRole('button',{name:'关闭对话框',exact:true}).click();
  const p=(await (await page.request.get('/api/projects')).json()).find((p:any)=>p.name==='UI 自动化项目');
  await page.request.put(`/api/projects/${p.id}`,{data:{...p,install_composer:true}});
  await page.locator('.project-row').filter({hasText:'UI 自动化项目'}).getByRole('button',{name:'启动',exact:true}).click();
  await expect(page.getByRole('heading',{name:'确认环境与启动方案',exact:true})).toBeVisible();
  await expect(page.getByRole('button',{name:/确认.*启动/})).toBeVisible();
  await page.screenshot({path:'docs/screenshots/startup-plan.png',fullPage:true});
  await page.request.put(`/api/projects/${p.id}`,{data:{...p,install_composer:false}});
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

test('PHP settings use Chinese fields and preserve a validated configuration',async({page})=>{
  await page.getByRole('navigation').getByRole('button',{name:'运行环境',exact:true}).click();
  const row=page.locator('.software-row').filter({hasText:'PHP 8.4'}).first();
  await row.getByRole('button',{name:'配置',exact:true}).click();
  await expect(page.getByRole('heading',{name:'PHP 配置',exact:true})).toBeVisible();
  await expect(page.getByLabel('单次请求内存上限',{exact:false})).toBeVisible();
  await page.getByLabel('单次请求内存上限',{exact:false}).fill('384M');
  await page.getByRole('button',{name:'校验并保存',exact:true}).click();
  await expect(page.getByText('配置已保存，重启关联项目后生效',{exact:true})).toBeVisible();
  await row.getByRole('button',{name:'配置',exact:true}).click();
  await expect(page.getByLabel('单次请求内存上限',{exact:false})).toHaveValue('384M');
  await page.screenshot({path:'docs/screenshots/php-config.png',fullPage:false});
  await page.getByRole('button',{name:'取消',exact:true}).click();
  await row.getByRole('button',{name:'扩展',exact:true}).click();
  await expect(page.getByText('图像与验证码',{exact:true})).toBeVisible();
  await page.screenshot({path:'docs/screenshots/php-extensions.png',fullPage:false});
});
test('real task output follows latest lines and respects scrolling history',async({page})=>{
  const projects=await (await page.request.get('/api/projects')).json();
  const project=projects.find((p:any)=>p.name==='UI 自动化项目');expect(project).toBeTruthy();
  writeFileSync(project.path+'/streaming.php',`<?php for($i=0;$i<60;$i++){echo 'PQS_LOG_'.str_pad((string)$i,3,'0',STR_PAD_LEFT).' '.str_repeat('x',160).PHP_EOL;usleep(160000);}`);
  const logName='动态日志验收 '+Date.now();
  const response=await page.request.post('/api/jobs',{data:{name:logName,kind:'php',project_id:project.id,cron:'0 2 * * *',timezone:'Asia/Shanghai',enabled:false,command:'streaming.php',args:[],timeout:60}});expect(response.ok()).toBeTruthy();const job=await response.json();
  await page.request.post(`/api/jobs/${job.id}/run`,{data:{}});
  await page.getByText(logName,{exact:true}).first().click();
  const log=page.getByLabel('任务实时日志');
  await expect(log).toContainText('PQS_LOG_010',{timeout:12000});
  await expect.poll(()=>log.evaluate(el=>el.scrollHeight-el.clientHeight-el.scrollTop)).toBeLessThan(48);
  await log.evaluate(el=>{el.scrollTop=0;el.dispatchEvent(new Event('scroll'));});
  await expect(log).toContainText('PQS_LOG_025',{timeout:12000});
  expect(await log.evaluate(el=>el.scrollTop)).toBeLessThan(3);
  await log.evaluate(el=>{el.scrollTop=el.scrollHeight;el.dispatchEvent(new Event('scroll'));});
  await expect(log).toContainText('PQS_LOG_059',{timeout:15000});
  await expect.poll(()=>log.evaluate(el=>el.scrollHeight-el.clientHeight-el.scrollTop)).toBeLessThan(48);
});

test('incompatible PHP is blocked and the recommended version can be applied',async({page})=>{
  test.skip(!existsSync('.pqs-test/workspace-under-test.json'),'Requires real workspace fixture');
  const fixture=JSON.parse(readFileSync('.pqs-test/workspace-under-test.json','utf8'));
  await page.request.post(`/api/projects/${fixture.id}/stop`,{data:{}});
  const row=page.locator('.project-row').filter({hasText:'RuoYi 前后端集成验收'});
  await row.getByRole('button',{name:'RuoYi 前后端集成验收',exact:true}).click();
  await page.getByRole('dialog').getByRole('button',{name:'运行环境',exact:true}).click();
  await page.getByRole('combobox',{name:'PHP 版本',exact:true}).selectOption('8.2');
  await page.getByRole('button',{name:'检查并启动',exact:true}).click();
  await expect(page.getByText(/所选 PHP 不满足依赖版本约束/)).toBeVisible();
  await expect(page.getByRole('button',{name:/确认.*启动/})).toBeDisabled();
  await page.getByRole('button',{name:'采用推荐版本',exact:true}).click();
  await expect(page.getByRole('dialog').getByRole('button',{name:/^(确认安装并启动|启动)$/})).toBeEnabled();
  await expect(page.getByText(/所选 PHP 不满足依赖版本约束/)).toHaveCount(0);
});
