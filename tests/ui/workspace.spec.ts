import { test, expect } from '@playwright/test';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { createConnection } from 'node:net';
const probe=(port:number)=>new Promise<boolean>(resolve=>{const socket=createConnection({host:'127.0.0.1',port});socket.once('connect',()=>{socket.destroy();resolve(true);});socket.once('error',()=>resolve(false));});
test('real RuoYi frontend, proxy, joint stop and persistent database',async({page})=>{
  test.setTimeout(90000);test.skip(!existsSync('.pqs-test/workspace-under-test.json'),'Run integration-workspace.py first');
  const fixture=JSON.parse(readFileSync('.pqs-test/workspace-under-test.json','utf8'));
  await page.request.post('/api/auth/login',{data:{password:readFileSync('.pqs-test/password','utf8')}});
  const apiBase='http://127.0.0.1:17390/api/';
  const project=await (await page.request.get(apiBase+`projects`)).json();
  if(!['running','app_error'].includes(project.find((p:any)=>p.id===fixture.id)?.status)){
    const plan=await (await page.request.get(apiBase+`projects/${fixture.id}/plan`)).json();
    const task=await (await page.request.post(apiBase+`projects/${fixture.id}/start`,{data:{approval:plan.approval}})).json();
    await expect.poll(async()=>{const result=await (await page.request.get(apiBase+`tasks/${task.id}`)).json();if(result.task.status==='failed')throw new Error(result.task.error);return result.task.status;},{timeout:35000}).toBe('success');
  }
  const captcha=page.waitForResponse(r=>r.url().includes('/dev-api/captchaImage')&&r.status()===200);
  await page.goto(`http://127.0.0.1:${fixture.frontend_port}/`);
  await expect(page.getByPlaceholder('账号',{exact:true})).toBeVisible({timeout:30000});
  await expect(page.getByPlaceholder('密码',{exact:true})).toBeVisible();
  const response=await captcha;expect((await response.json()).img).toBeTruthy();
  const image=page.locator('img[src^="data:image"]').first();
  await expect.poll(()=>image.evaluate((el:any)=>el.naturalWidth)).toBeGreaterThan(0);
  await page.screenshot({path:'docs/screenshots/ruoyi-login.png',fullPage:true});
  // API requests use absolute URLs after navigating to the project frontend.
  const base='http://127.0.0.1:17390/api/';
  const before=await (await page.request.post(base+`connections/${fixture.id}/query`,{data:{sql:'SHOW TABLES'}})).json();
  expect((await page.request.post(base+`projects/${fixture.id}/stop`,{data:{}})).ok()).toBeTruthy();
  await expect.poll(()=>probe(fixture.frontend_port)).toBeFalsy();
  await expect.poll(()=>probe(fixture.backend_port)).toBeFalsy();
  const plan=await (await page.request.get(base+`projects/${fixture.id}/plan`)).json();
  const task=await (await page.request.post(base+`projects/${fixture.id}/start`,{data:{approval:plan.approval}})).json();
  await expect.poll(async()=>{const d=await (await page.request.get(base+`tasks/${task.id}`)).json();if(d.task.status==='failed')throw new Error(d.task.error);return d.task.status;},{timeout:35000}).toBe('success');
  const after=await (await page.request.post(base+`connections/${fixture.id}/query`,{data:{sql:'SHOW TABLES'}})).json();expect(after.rows.length).toBe(before.rows.length);
  expect((await page.request.post(base+`projects/${fixture.id}/stop`,{data:{}})).ok()).toBeTruthy();
  const report=JSON.parse(readFileSync('docs/workspace-acceptance-results.json','utf8'));
  report.results.push(...['Real browser renders RuoYi login and captcha image','Joint stop releases frontend and backend ports','Restart preserves initialized database'].map(name=>({test:name,status:'passed',detail:''})));
  report.results=[...new Map(report.results.map((result:any)=>[result.test,result])).values()];
  writeFileSync('docs/workspace-acceptance-results.json',JSON.stringify(report,null,2)+'\n');
});
