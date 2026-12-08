import {test,expect} from '@playwright/test';
import {readFileSync,existsSync} from 'node:fs';
import {randomUUID} from 'node:crypto';
import {createConnection} from 'node:net';
const base='http://127.0.0.1:17390/api/';
async function api(page:any,path:string,method='GET',data?:any){const r=await page.request.fetch(base+path,{method,data});expect(r.ok(),await r.text()).toBeTruthy();return r.json();}
async function task(page:any,t:any){await expect.poll(async()=>{const d=await api(page,'tasks/'+t.id);if(d.task.status==='failed')throw new Error(d.task.error);return d.task.status;},{timeout:40000}).toBe('success');}
function redis(port:number,args:string[]){return new Promise<string>((resolve,reject)=>{const s=createConnection({host:'127.0.0.1',port});s.setTimeout(5000);s.on('timeout',()=>{s.destroy();reject(new Error('Redis response timeout'));});s.once('error',reject);s.once('connect',()=>s.write('*'+args.length+'\r\n'+args.map(a=>'$'+Buffer.byteLength(a)+'\r\n'+a+'\r\n').join('')));s.once('data',data=>{s.destroy();resolve(data.toString());});});}
test.beforeEach(async({page})=>{await page.goto('/');await page.getByLabel('管理员密码').fill(readFileSync('.pqs-test/password','utf8'));await page.getByRole('button',{name:'登录',exact:true}).click();await expect(page.getByRole('navigation',{name:'主导航'})).toBeVisible();});
test('about menu shows the requested author email and repository',async({page})=>{
 await page.getByRole('button',{name:'关于我们',exact:true}).click();await expect(page.getByRole('heading',{name:'关于我们',exact:true})).toBeVisible();await expect(page.getByText('饮风一笑',{exact:true})).toBeVisible();await expect(page.getByRole('link',{name:'24519660@qq.com'})).toHaveAttribute('href','mailto:24519660@qq.com');await expect(page.getByRole('button',{name:/github.com\/fangzhouxiaohai\/php-quick-start/})).toBeVisible();await page.screenshot({path:'docs/screenshots/about.png'});
});
test('MySQL project and root passwords apply and survive an authenticated service restart',async({page})=>{
 test.setTimeout(90000);const r=(await api(page,'runtimes')).find((r:any)=>r.component==='mysql'&&r.managed);const svc=await api(page,`runtimes/${r.id}/service`,'POST',{});await api(page,`services/${svc.id}/start`,'POST',{});
 try{
  await page.getByRole('navigation').getByRole('button',{name:'运行环境',exact:true}).click();await page.getByRole('button',{name:'MySQL',exact:true}).click();const row=page.locator('.service-row').filter({hasText:svc.name}).filter({hasText:String(svc.port)});await row.getByRole('button',{name:'密码',exact:true}).click();
  const secret="Pqs'\\#中_"+randomUUID();await page.getByLabel('新密码',{exact:true}).fill(secret);await page.getByLabel('确认新密码',{exact:true}).fill(secret);await page.getByRole('button',{name:'保存并应用',exact:true}).click();await expect(page.getByText('密码已更新，关联连接与项目配置已同步',{exact:true})).toBeVisible();
  const info=await api(page,`services/${svc.id}/credentials`);expect(!JSON.stringify(info).includes(secret)).toBeTruthy();expect((await api(page,`connections/${svc.id}/query`,'POST',{sql:'SELECT 42 AS result'})).rows[0][0]).toBe(42);
  await api(page,`services/${svc.id}/credentials`,'PUT',{account:'admin',password:'Admin_'+randomUUID(),confirmed:true});await api(page,`services/${svc.id}/restart`,'POST',{confirmed:true});expect((await api(page,`connections/${svc.id}/query`,'POST',{sql:'SELECT 42 AS result'})).rows[0][0]).toBe(42);
 }finally{await api(page,`services/${svc.id}/stop`,'POST',{confirmed:true});}
});
test('Redis rejects unauthenticated requests and preserves its password across config rollback and restart',async({page})=>{
 test.setTimeout(60000);const r=(await api(page,'runtimes')).find((r:any)=>r.component==='redis'&&r.managed);const svc=await api(page,`runtimes/${r.id}/service`,'POST',{});await api(page,`services/${svc.id}/start`,'POST',{});
 try{
  const secret="Redis'\\#中_"+randomUUID();await page.getByRole('navigation').getByRole('button',{name:'运行环境',exact:true}).click();await page.getByRole('button',{name:'Redis',exact:true}).click();const row=page.locator('.service-row').filter({hasText:svc.name}).filter({hasText:String(svc.port)});await row.getByRole('button',{name:'密码',exact:true}).click();await page.getByLabel('新密码',{exact:true}).fill(secret);await page.getByLabel('确认新密码',{exact:true}).fill(secret);await page.getByRole('button',{name:'保存并应用',exact:true}).click();await expect(page.getByText('密码已更新，关联连接与项目配置已同步',{exact:true})).toBeVisible();
  expect(await redis(svc.port,['PING'])).toContain('NOAUTH');expect((await redis(svc.port,['AUTH',secret])).startsWith('+OK')).toBeTruthy();
  const config=await api(page,`services/${svc.id}/config`);await api(page,`services/${svc.id}/config`,'PUT',{revision:config.revision,values:{maxmemory:'64M'}});await api(page,`services/${svc.id}/config-rollback`,'POST',{});await api(page,`services/${svc.id}/restart`,'POST',{confirmed:true});expect((await redis(svc.port,['AUTH',secret])).startsWith('+OK')).toBeTruthy();expect(await redis(svc.port,['PING'])).toContain('NOAUTH');
 }finally{await api(page,`services/${svc.id}/stop`,'POST',{confirmed:true});}
});
test('RuoYi project database and Redis passwords synchronize and work after a project restart',async({page})=>{
 test.setTimeout(100000);test.skip(!existsSync('.pqs-test/workspace-under-test.json'),'Isolated workspace required');const f=JSON.parse(readFileSync('.pqs-test/workspace-under-test.json','utf8'));await api(page,`projects/${f.id}/stop`,'POST',{});let p=(await api(page,'projects')).find((p:any)=>p.id===f.id);p={...p,php:'8.4',install_composer:false};await api(page,`projects/${p.id}`,'PUT',p);await task(page,await api(page,`projects/${p.id}/start`,'POST',{direct:true}));
 try{
  const mysql='Project_'+randomUUID(),redisPassword='ProjectRedis_'+randomUUID();await api(page,`services/${p.id}-mysql/credentials`,'PUT',{account:'project',password:mysql,confirmed:true});await api(page,`services/${p.id}-redis/credentials`,'PUT',{password:redisPassword,confirmed:true});let env=readFileSync(p.path+'/.env','utf8');expect(env.includes(mysql)&&env.includes(redisPassword)).toBeTruthy();await api(page,`projects/${p.id}/stop`,'POST',{});await task(page,await api(page,`projects/${p.id}/start`,'POST',{direct:true}));const response=await page.request.get(`http://127.0.0.1:${p.port}/captchaImage`);expect((await response.json()).code).toBe(200);expect((await api(page,`connections/${p.id}/query`,'POST',{sql:'SELECT 42 AS result'})).rows[0][0]).toBe(42);
 }finally{await api(page,`projects/${p.id}/stop`,'POST',{});}
});
