const { spawn } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const localAppData = process.env.LOCALAPPDATA || path.join(os.homedir(), 'AppData', 'Local');
const defaultCmd = path.join(localAppData, 'Programs', 'DeepSeek Harness', 'resources', 'runtime', 'cli', 'bin', 'dsh.cmd');
const cmd = process.env.DSH_BIN || (fs.existsSync(defaultCmd) ? defaultCmd : 'dsh');
const cwd = process.env.SCREENWORD_CWD || path.resolve(__dirname, '..');
const child = spawn('cmd.exe', ['/d','/s','/c', `"${cmd}" --profile acp`], { cwd, windowsHide: true, stdio: ['pipe','pipe','pipe'] });
let buf = '';
const pending = new Map();
let nextId = 1;
function send(method, params) {
  const id = nextId++;
  const line = JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n';
  child.stdin.write(line);
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => { pending.delete(id); reject(new Error('timeout ' + method)); }, 120000);
    pending.set(id, { resolve, reject, timer });
  });
}
child.stdout.setEncoding('utf8');
child.stdout.on('data', d => {
  buf += d;
  let idx;
  while ((idx = buf.indexOf('\n')) >= 0) {
    const line = buf.slice(0, idx).trim(); buf = buf.slice(idx+1);
    if (!line) continue;
    let msg; try { msg = JSON.parse(line); } catch { console.log('BAD', line); continue; }
    if (msg.id && pending.has(msg.id)) {
      const p = pending.get(msg.id); pending.delete(msg.id); clearTimeout(p.timer); p.resolve(msg);
    } else if (msg.method === 'session/update') {
      const u = msg.params?.update;
      console.log('UPDATE', JSON.stringify(u).slice(0,1000));
    } else if (msg.method) {
      console.log('REQ', msg.method, JSON.stringify(msg.params).slice(0,500));
      child.stdin.write(JSON.stringify({ jsonrpc:'2.0', id: msg.id, result:{ outcome:{ outcome:'cancelled' } } }) + '\n');
    } else {
      console.log('MSG', JSON.stringify(msg).slice(0,2000));
    }
  }
});
child.stderr.setEncoding('utf8');
child.stderr.on('data', d => process.stderr.write('STDERR '+d));
child.on('exit', code => console.log('EXIT', code));
(async () => {
  try {
    const init = await send('initialize', { protocolVersion: 1, clientCapabilities: { fs: { readTextFile: false, writeTextFile: false }, terminal: false }, clientInfo: { name: 'ScreenWordProbe', version: '0.1' } });
    console.log('INIT', JSON.stringify(init).slice(0,4000));
    const ns = await send('session/new', { cwd, mcpServers: [] });
    console.log('NEW', JSON.stringify(ns).slice(0,4000));
    const sid = ns.result?.sessionId;
    if (!sid) throw new Error('no session id');
    const text = '你是游戏英汉查词助手。只用简体中文给出所选单词或短语最常见、最贴近游戏语境的简短释义。如果选中的是一句话，只输出这句话的中文译文。不要附加英文原文、音标、例句、解释或 Markdown。输入是待翻译文本。\n\nAll packed and ready to rock. Let\'s move!';
    const pr = await send('session/prompt', { sessionId: sid, prompt: [{ type: 'text', text }] });
    console.log('PROMPT', JSON.stringify(pr).slice(0,2000));
  } catch (e) { console.error('ERR', e.stack || e); }
  finally { child.kill(); setTimeout(()=>process.exit(0), 500); }
})();
