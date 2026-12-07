import { test,expect } from '@playwright/test';
import { readFileSync,existsSync } from 'node:fs';
import { homedir } from 'node:os';
const password=()=>readFileSync('.pqs-test/password','utf8');
async function call(page:any,path:string,method='GET',data?:any){const response=await page.request.fetch('http://127.0.0.1:17390/api/'+path,{method,data});expect(response.ok(),await response.text()).toBeTruthy();return response.json();}
async function finish(page:any,t:any){await expect.poll(async()=>{const d=await call(page,'tasks/'+t.id);if(d.task.status==='failed')throw new Error(d.task.error);return d.task.status;},{timeout:40000}).toBe('success');}
test.beforeEach(async({page})=>{await page.goto('/');await page.getByLabel('管理员密码').fill(password());await page.getByRole('button',{name:'登录',exact:true}).click();await expect(page.getByRole('navigation',{name:'主导航'})).toBeVisible();});
test('unified list, expanded Chinese settings, framework defaults and editable rules',async({page})=>{
 await page.getByRole('navigation').getByRole('button',{name:'运行环境',exact:true}).click();
 await expect(page.getByRole('heading',{name:'已登记环境',exact:true})).toHaveCount(0);
 const row=page.locator('.software-row').filter({hasText:'PHP 8.4'}).first();await row.getByRole('button',{name:'配置',exact:true}).click();
 await page.getByLabel('搜索配置',{exact:true}).fill('会话存储位置');await expect(page.getByLabel('会话存储位置',{exact:false})).toBeVisible();
 await page.getByRole('button',{name:'取消',exact:true}).click();
 await page.getByRole('navigation').getByRole('button',{name:'项目',exact:true}).click();
 await page.getByRole('button',{name:'UI 自动化项目',exact:true}).click();
 await page.getByRole('combobox',{name:'项目类型',exact:true}).selectOption('ThinkPHP');
 await page.getByRole('button',{name:'伪静态',exact:true}).click();await expect(page.getByLabel('伪静态规则',{exact:true})).toHaveValue(/s=\$uri/);
 await page.getByRole('button',{name:'基本设置',exact:true}).click();await page.getByRole('combobox',{name:'项目类型',exact:true}).selectOption('Laravel');
 await page.getByRole('button',{name:'伪静态',exact:true}).click();await expect(page.getByLabel('伪静态规则',{exact:true})).toHaveValue('try_files $uri $uri/ /index.php?$query_string;');
 await page.getByLabel('伪静态规则',{exact:true}).fill('try_files $uri $uri/ /index.php?$query_string;');
 await page.getByRole('button',{name:'校验配置',exact:true}).click();await expect(page.getByText('伪静态校验通过',{exact:true})).toBeVisible();
 await page.getByRole('button',{name:'保存设置',exact:true}).click();
 const p=(await call(page,'projects')).find((p:any)=>p.name==='UI 自动化项目');expect(p.rewrite_rules).toContain('try_files');
 const response=await page.request.post(`/api/projects/${p.id}/rewrite-check`,{data:{rules:'include /etc/passwd;'}});expect(response.ok()).toBeFalsy();
});
test('Nginx MySQL Redis and PHP instances support independent lifecycle and validated config',async({page})=>{
 test.setTimeout(120000);
 const runtimes=await call(page,'runtimes');
 for(const component of ['nginx','redis','php','mysql']){
  const candidates=runtimes.filter((r:any)=>r.component===component);const runtime=candidates.find((r:any)=>r.bin.includes('full-v1'))||candidates.find((r:any)=>r.managed)||candidates[0];expect(runtime).toBeTruthy();
  const svc=await call(page,`runtimes/${runtime.id}/service`,'POST',{});
  try{
   await call(page,`services/${svc.id}/start`,'POST',{});let services=await call(page,'services');expect(services.find((s:any)=>s.id===svc.id).status).toBe('running');
   const config=await call(page,`services/${svc.id}/config`);expect(config.schema.length).toBeGreaterThan(5);
   const [key,value]=component==='nginx'?['keepalive_timeout','45s']:component==='redis'?['maxmemory','32M']:component==='mysql'?['max_connections','80']:['pm.max_children','6'];
   await call(page,`services/${svc.id}/config`,'PUT',{revision:config.revision,values:{[key]:value}});
   expect((await call(page,`services/${svc.id}/config`)).values[key]).toBe(value);
   await call(page,`services/${svc.id}/${component==='nginx'?'reload':'restart'}`,'POST',{confirmed:true});
   expect((await call(page,'services')).find((s:any)=>s.id===svc.id).pending).toBe(false);
   if(component==='nginx'){const response=await page.request.get('http://127.0.0.1:'+svc.port);expect(response.status()).toBe(200);}
   const latest=await call(page,`services/${svc.id}/config`);const invalid=await page.request.put(`/api/services/${svc.id}/config`,{data:{revision:latest.revision,values:{[key]:'bad;\nbind 0.0.0.0'}}});expect(invalid.ok()).toBeFalsy();
   await call(page,`services/${svc.id}/config-rollback`,'POST',{});
   await call(page,`services/${svc.id}/restart`,'POST',{confirmed:true});
  }finally{await call(page,`services/${svc.id}/stop`,'POST',{confirmed:true});}
  expect((await call(page,'services')).find((s:any)=>s.id===svc.id).status).toBe('stopped');
 }
});
test('PHP 8.5 RuoYi captcha returns valid JSON and a decoded image through direct and proxy paths',async({page})=>{
 test.setTimeout(100000);const bin=homedir()+'/.local/share/php-quick-start/runtimes/php-8.5-full-v1/bin/php';test.skip(!existsSync(bin)||!existsSync('.pqs-test/workspace-under-test.json'),'Requires PHP 8.5 and isolated RuoYi workspace');
 await call(page,'runtimes/register','POST',{component:'php',bin});const fixture=JSON.parse(readFileSync('.pqs-test/workspace-under-test.json','utf8'));
 const p=(await call(page,'projects')).find((p:any)=>p.id===fixture.id);await call(page,`projects/${p.id}/stop`,'POST',{});
 const changed={...p,php:'8.5',install_composer:false,deprecation_compatibility:true};await call(page,`projects/${p.id}`,'PUT',changed);
 try{
  const plan=await call(page,`projects/${p.id}/plan`);expect(plan.effective_php).toBe('8.4');expect(plan.requires_install).toBe(false);await finish(page,await call(page,`projects/${p.id}/start`,'POST',{direct:true}));
  for(const url of [`http://127.0.0.1:${p.port}/captchaImage`,`http://127.0.0.1:${p.frontend_port}${p.frontend_proxy}/captchaImage`]){
   const response=await page.request.get(url);const raw=await response.text();const data=JSON.parse(raw);expect(data.code).toBe(200);expect(data.img).toBeTruthy();const bytes=Buffer.from(data.img,'base64');expect(bytes.subarray(0,3).toString()).toBe('GIF');expect(bytes.at(-1)).toBe(59);
  }
  await page.goto(`http://127.0.0.1:${p.frontend_port}/`);const image=page.locator('img[src^="data:image"]').first();await expect.poll(()=>image.evaluate((el:any)=>el.naturalWidth)).toBeGreaterThan(0);await page.screenshot({path:'docs/screenshots/captcha-php85.png'});
 }finally{await call(page,`projects/${p.id}/stop`,'POST',{});await call(page,`projects/${p.id}`,'PUT',{...p,status:'stopped'});}
});
