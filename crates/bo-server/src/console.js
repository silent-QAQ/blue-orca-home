'use strict';
const $ = id => document.getElementById(id);
const make = (tag, text = '') => Object.assign(document.createElement(tag), {textContent: text});
const select = (id, items, label = item => item.name) => {
  $(id).replaceChildren(...items.map(item => new Option(label(item), item.id)));
};
let session, creating, providers = [], snapshot, current, turn, pending, before, loading, timer;
let townConnected = false;
let townStream;
const pageSize = 24;

function notice(message = '') {
  const label = $('previewPanel').open ? $('previewPanel').querySelector('.error') : document.querySelector('dialog[open] .error') || $('notice');
  label.textContent = message;
  clearTimeout(timer);
  if (message) timer = setTimeout(() => { label.textContent = ''; }, 6500);
}
function on(id, event, task) {
  $(id).addEventListener(event, async e => {
    if (event === 'submit') e.preventDefault();
    notice();
    const button = e.submitter || (e.currentTarget.tagName === 'BUTTON' ? e.currentTarget : null);
    if (button) button.disabled = true;
    try { await task(e); }
    catch (err) { notice(err.message); }
    finally { if (button) button.disabled = false; }
  });
}
async function request(path, data) {
  const headers = {'Content-Type':'application/json'};
  if (session) headers['X-Orca-Session'] = session;
  const r = await fetch('/api/' + path, data === undefined ? {} : {
    method:'POST', headers, body:JSON.stringify(data), redirect:'error',
  });
  if (r.status === 401 && path !== 'town') { location.reload(); throw Error('请重新解锁'); }
  if (!r.ok) {
    const reason = await r.json().catch(() => ({}));
    throw Object.assign(Error(reason.error || reason.message || '本机请求失败，请检查服务'), {status:r.status});
  }
  return path === 'chat' ? r : r.json();
}
const command = (op, fields = {}) => request('command', {op, ...fields});
const connection = (op, fields = {}) => request('connections', {op, ...fields});

async function start() {
  const info = await request('status');
  $('status').textContent = `本机就绪 · v${info.version}`;
  creating = (await request('setup')).create;
  $('welcome').textContent = creating ? '设置本机口令' : '解锁本机控制台';
  $('hint').textContent = creating ? '请设置至少 8 个字符的口令，用于加密模型密钥。请妥善保存，遗失后无法解密。' : '请输入本机口令。解锁后，先前的控制台会话将退出。';
  $('enter').textContent = creating ? '创建并进入' : '解锁';
  $('repeat').hidden = !creating;
  $('confirm').required = creating;
  $('unlock').hidden = false;
  $('password').focus();
}
on('unlock', 'submit', async () => {
  const password = $('password').value;
  if (creating && password !== $('confirm').value) throw Error('两次输入的口令不同');
  $('unlock').reset();
  session = (await request('unlock', {password, create:creating})).session;
  $('gate').hidden = true;
  $('workspace').hidden = $('lock').hidden = false;
  await refresh();
  await showSession(snapshot.sessions[0].id);
});
on('lock','click', async () => {
  await request('logout', {});
  location.reload();
});
window.addEventListener('pageshow', event => { if (event.persisted) location.reload(); });
for (const button of document.querySelectorAll('[data-close]')) {
  button.onclick = () => button.closest('dialog').close();
}

async function refresh() {
  [snapshot, providers] = await Promise.all([command('snapshot'), connection('list')]);
  snapshot.sessions.push(...(snapshot.agents || []));
  select('persona', snapshot.personas);
  select('model', [{id:'', name:'选择聊天模型'}, ...snapshot.models], m => {
    const p = providers.find(item => item.id === m.provider_id);
    return p ? `${m.name} · ${p.name}` : m.name;
  });
  $('model').value = snapshot.bindings.chat || '';
  $('model').options[0].disabled = true;
  $('setup').hidden = Boolean(snapshot.bindings.chat);
  $('guide').textContent = snapshot.bindings.chat ? '输入消息，开始这段对话。' : '先添加一个连接，再选择要使用的聊天模型。';
  $('sessions').replaceChildren(...snapshot.sessions.map(item => {
    const button = make('button', sessionTitle(item));
    button.title = item.title;
    button.dataset.id = item.id;
    button.classList.toggle('selected', current === item.id);
    button.onclick = () => showSession(item.id).catch(e => notice(e.message));
    return button;
  }));
}
on('model','change', async () => {
  try {
    await promote('chat', $('model').value);
    await refresh();
  } catch (e) { $('model').value = snapshot.bindings.chat || ''; throw e; }
});
function action(label, task, style = '') {
  const button = make('button',label);
  button.type = 'button';
  button.className = style;
  button.onclick = async () => {
    notice();
    button.disabled = true;
    try { await task(button); }
    catch (err) { notice(err.message); }
    finally { button.disabled = false; }
  };
  return button;
}
function group(style, ...children) {
  const box = make('div');
  box.className = style;
  box.append(...children);
  return box;
}
const activeSession = () => snapshot.sessions.find(row => row.id === current);
const sessionTitle = row => row.id.startsWith('agent:') ? `Agent · ${row.title}` : row.title;
let editingSession, creatingAgent;
function editSession(row, agent = false) {
  if (loading || turn) return;
  editingSession = row?.id;
  creatingAgent = !row && agent;
  $('sessionTitle').textContent = row ? '会话设置' : creatingAgent ? '新建 Agent 任务' : '新建会话';
  $('saveSession').textContent = row ? '保存会话' : '创建会话';
  $('trashSession').hidden = !row;
  $('topic').value = row?.title || (creatingAgent ? '新任务' : '新对话');
  $('persona').value = row?.persona_id || snapshot.personas[0].id;
  $('isolated').checked = creatingAgent || Boolean(row?.isolated);
  $('create').showModal();
  $('topic').select();
}
on('new','click', () => editSession());
on('newAgent','click', () => editSession(null, true));
on('editSession','click', () => editSession(activeSession()));
on('sessionForm','submit', async () => {
  const fields = {id:editingSession, kind:creatingAgent ? 'agent' : undefined, title:$('topic').value.trim(), persona_id:$('persona').value, isolated:$('isolated').checked};
  if (editingSession && activeSession().isolated && !fields.isolated && !window.confirm('关闭隔离后，当前会话中其他人格的历史也可用于后续对话。继续吗？')) return;
  const {id} = await command('put_session', fields);
  await refresh();
  $('create').close();
  await showSession(id);
});
on('trashSession','click', async () => {
  if (!editingSession || !window.confirm(`将“${activeSession().title}”及其对话移入回收站？`)) return;
  await command('trash',{session_id:editingSession});
  await refresh();
  $('create').close();
  await showSession(snapshot.sessions[0].id);
});
on('trash','click', async () => {
  if (loading) return;
  await refresh();
  $('trashRows').replaceChildren(...snapshot.trash.map(row => group('entry row', make('span',row.title), action('恢复',async () => {
    await command('restore',{session_id:row.id});
    await refresh();
    $('trashPanel').close();
    if (!row.id.startsWith('design:')) await showSession(row.id);
  }))));
  if (!snapshot.trash.length) $('trashRows').textContent = '回收站为空';
  $('trashPanel').showModal();
});
async function townCall(path, payload) {
  try {
    if (path.startsWith('/api/v1/files/')) {
      const headers = {'X-Orca-Session':session};
      if (payload) headers['Content-Type'] = 'application/octet-stream';
      const id = path.slice('/api/v1/files/'.length).split('/').map(encodeURIComponent).join('/');
      const response = await fetch('/api/town/files/' + id, {
        method:payload ? 'POST' : 'GET', headers, body:payload, redirect:'error', cache:'no-store',
      });
      if (!response.ok) {
        const reason = await response.json().catch(() => ({}));
        throw Object.assign(Error(reason.message || reason.error || '小镇文件传输失败'), {status:response.status});
      }
      return payload ? response.json() : response.blob();
    }
    return await request('town', {op:'request', path, payload});
  } catch (err) {
    if (err.status === 401) clearTown();
    throw err;
  }
}
async function townListen(frame) {
  const stream = townStream = new AbortController();
  const signal = stream.signal;
  const headers = {'X-Orca-Session':session, 'Content-Type':'application/json'};
  while (!signal.aborted && frame.isConnected) {
    try {
      const response = await fetch('/api/town', {
        method:'POST', headers, body:JSON.stringify({op:'live'}), redirect:'error', signal,
      });
      if (response.status === 401) { clearTown(); return; }
      if (response.ok) {
        const reader = response.body.getReader();
        while (!(await reader.read()).done && !signal.aborted && frame.isConnected)
          frame.contentWindow.feed();
      }
    } catch { /* 定时同步在断线期间继续运行。 */ }
    if (!signal.aborted) await new Promise(resolve => setTimeout(resolve, 2000));
  }
}
function closeTownFrame() {
  townStream?.abort();
  $('townBody').replaceChildren();
}
function clearTown() {
  townConnected = false;
  $('townLoginForm').hidden = false;
  $('townBody').hidden = true;
  closeTownFrame();
  $('townPassword').value = '';
}
function townRefresh() {
  if (!townConnected || !$('townPanel').open) return;
  closeTownFrame();
  const frame = make('iframe');
  frame.title = '小镇与社交';
  frame.src = '/town';
  frame.addEventListener('load', () => {
    if (frame.isConnected) townListen(frame);
  }, {once:true});
  $('townBody').replaceChildren(frame);
}
on('townPanel','close', closeTownFrame);
on('town','click', () => {
  $('townPanel').showModal();
  $('townLoginForm').hidden = townConnected;
  $('townBody').hidden = !townConnected;
  townRefresh();
});
on('townLoginForm','submit', async () => {
  await request('town', {
    op:'login',
    base:$('townBase').value.trim(),
    email:$('townEmail').value.trim(),
    password:$('townPassword').value,
  });
  $('townPassword').value = '';
  await townCall('/api/v1/game/join', {});
  townConnected = true;
  $('townLoginForm').hidden = true;
  $('townBody').hidden = false;
  townRefresh();
});
on('townRefresh','click', townRefresh);
on('townLogout','click', async () => {
  try {
    if (townConnected) await townCall('/api/v1/auth/logout', {});
  } finally {
    clearTown();
    await request('town', {op:'logout'});
  }
});
function editProfile() {
  const p = snapshot.personas.find(item => item.id === $('profileChoice').value);
  $('profileName').value = p?.name || '';
  $('profilePrompt').value = p?.prompt || '';
}
function chooseProfile(id) {
  select('profileChoice',[{name:'＋ 新建人格',id:''}, ...snapshot.personas]);
  $('profileChoice').value = id;
  editProfile();
}
on('profiles','click', () => {
  chooseProfile(activeSession().persona_id);
  $('profilePanel').showModal();
});
on('profileChoice','change', editProfile);
on('profileForm','submit', async () => {
  const name = $('profileName').value.trim(), prompt = $('profilePrompt').value;
  if (!name || !prompt.trim() || new TextEncoder().encode(prompt).length > 65536) throw Error('请填写名称和提示词，提示词最多 64 KiB');
  const {id} = await command('put_persona',{id:$('profileChoice').value || undefined,name,prompt});
  await refresh();
  chooseProfile(id);
  notice('人格已保存，可在会话设置中选用');
});

function message(role, text = '', reasoning = '') {
  const card = make('article');
  card.className = role === 'user' ? 'user' : 'assistant';
  const thought = make('details'), note = make('div', reasoning), body = make('p',text), meta = make('small');
  meta.className = 'muted';
  meta.hidden = true;
  thought.hidden = !reasoning;
  thought.append(make('summary','思考过程'), note);
  card.append(make('strong', role === 'user' ? '你' : '助手'), thought, body, meta);
  if (text) renderMarkers(body, text);
  return {card, thought, note, body, meta};
}
function showTools(rows) {
  $('tools').hidden = !rows.length;
  $('records').replaceChildren(...rows.map(row => {
    const voice = row.name === 'voice_say';
    const status = row.ok === true ? '成功' : row.ok === false ? '未完成' : '结果未知';
    const reason = voice && !row.ok && row.reason ? ` · ${row.reason}` : '';
    return make('p', `${voice ? '语音合成' : row.name} · ${status}${reason} · ${row.call_id || ''}`);
  }));
}
function bottom() { $('scroll').scrollTop = $('scroll').scrollHeight; }
async function history(older = false) {
  if (loading) return;
  loading = true;
  const height = $('scroll').scrollHeight;
  try {
    const rows = await command('history', {session_id:current, limit:pageSize, before:older ? before : undefined});
    const cards = rows.map(row => message(row.role, row.text, row.reasoning || '').card);
    if (older) $('messages').prepend(...cards);
    else $('messages').replaceChildren(...cards);
    before = rows[0]?.seq;
    $('older').hidden = !before || before <= 1;
    $('empty').hidden = Boolean($('messages').childElementCount);
    if (older) $('scroll').scrollTop += $('scroll').scrollHeight - height;
    else bottom();
  } finally { loading = false; }
}
on('older','click', () => history(true));
async function showSession(id) {
  if (turn || loading) return;
  if (current !== id) {
    $('text').value = '';
    attachments.clear();
    drawAttachments();
  }
  current = id;
  $('title').textContent = sessionTitle(activeSession());
  $('plans').hidden = !id.startsWith('agent:');
  $('community').hidden = $('plans').hidden;
  $('text').placeholder = id.startsWith('agent:') ? '输入任务要求，工具按权限执行' : '输入消息，普通聊天不调用工具';
  for (const button of $('sessions').children) button.classList.toggle('selected',button.dataset.id === id);
  $('state').textContent = '';
  $('messages').replaceChildren();
  $('older').hidden = $('empty').hidden = true;
  showTools([]);
  await history();
  const rows = await command('tool_history', {session_id:id});
  if (id === current && !turn) showTools(rows);
}
on('community','click', async () => {
  const session_id = current;
  const names = {qzone_diary:'QQ 空间日记',qzone_reply:'QQ 空间回复',bili_comment:'B 站评论',heybox_post:'小黑盒发帖',heybox_comment:'小黑盒评论'};
  async function load() {
    const [rows, publishers] = await Promise.all([
      command('community_drafts',{session_id}),
      command('community_publish_options'),
    ]);
    if (current !== session_id) return;
    $('communityRows').replaceChildren(make('p',rows.length ? '请核对选题、角度和数字依据。复制后需自行到平台发布。' : '暂无草稿，可让 Agent 起草日记、帖子或评论。'));
    for (const row of rows) {
      const card = make('section');
      const editable = row.state === 'draft';
      card.append(make('h3',`${names[row.kind]} · 第 ${row.version} 版 · ${{draft:'草稿',unknown:'待核实',reported:row.platform_receipt ? `平台已确认 · 回执 ${row.platform_receipt}` : '本人已标记发布'}[row.state]}`));
      const inputs = {};
      for (const [key,title] of Object.entries({topic:'选题',angle:'角度',target:'目标（更换需重新起草）',body:'正文',source:'依据链接'})) {
        if (key === 'target' && !row.target) continue;
        const label = make('label',title);
        const field = inputs[key] = make('textarea');
        field.rows = key === 'body' ? 6 : 2;
        field.value = row[key];
        field.readOnly = !editable || key === 'target';
        label.append(field);
        card.append(label);
      }
      const changed = () => Object.keys(inputs).some(k => inputs[k].value !== row[k]);
      const reviewed = make('input');
      reviewed.type = 'checkbox';
      async function change(action,draft) {
        const result = await command('change_community_draft',{session_id,id:row.id,version:row.version,action,draft,
          numbers_reviewed_version:action === 'handoff' && reviewed.checked ? row.version : undefined});
        try {
          if (action === 'handoff') {
            try { await navigator.clipboard.writeText(result.body); }
            catch { throw Error('复制未完成。请核实未发布后再恢复草稿。'); }
            notice('已复制正文，请自行到平台发布。');
          }
        } finally { await load(); }
      }
      if (editable) {
        card.append(make('p',row.issues.join('；') || (row.numeric ? '含疑似数字，来源尚未核实。' : '请人工核对内容。')));
        if (row.numeric && !row.issues.length) {
          const label = make('label');
          label.append(reviewed, `已对照来源核实第 ${row.version} 版的数字、单位、时间和比较基准`);
          card.append(label);
        }
        const copy = action('确认并复制正文', () => {
          if (!changed() && confirm(`已核实内容及依据，复制这版${names[row.kind]}用于手动发布？`)) return change('handoff');
        });
        const save = action('保存并重新检查', () => {
          if (changed()) return change('edit',{kind:row.kind,target:'',...Object.fromEntries(Object.entries(inputs).map(([k,v])=>[k,v.value]))});
        });
        const account = publishers[row.kind];
        const publish = typeof account === 'string' ? action('确认并发布', async () => {
          const destination = row.target ? `目标：${row.target}` : `标题：${row.topic}`;
          if (changed() || !confirm(`以配置的账号 ${account} 发布第 ${row.version} 版${names[row.kind]}？\n${destination}`)) return;
          try {
            const result = await command('publish_community_draft', {
              session_id,id:row.id,version:row.version,account,
              numbers_reviewed_version:reviewed.checked ? row.version : undefined,
            });
            notice(result.state === 'reported' ? `平台已确认 · 回执 ${result.platform_receipt}` :
              result.state === 'draft' ? '未完成发布，草稿仍可编辑。' : '请先到平台核实发布结果，避免重复发送。');
          } finally { await load(); }
        }) : null;
        const update = () => {
          save.disabled = !changed();
          reviewed.disabled = changed();
          if (reviewed.disabled) reviewed.checked = false;
          copy.disabled = changed() || !!row.issues.length || (row.numeric && !reviewed.checked);
          if (publish) publish.disabled = copy.disabled;
        };
        card.oninput = update;
        update();
        card.append(save,copy);
        if (publish) card.append(publish);
      }
      if (row.state === 'unknown') {
        if (row.kind === 'qzone_diary' || row.kind === 'heybox_post') {
          card.append(action('复制标题', async () => {
            await navigator.clipboard.writeText(row.topic);
            notice('已复制选题作为标题。');
          }));
          const platform = make('a', row.kind === 'qzone_diary' ? '打开 QQ 空间' : '打开小黑盒');
          platform.href = row.kind === 'qzone_diary' ? 'https://i.qq.com/' : 'https://www.xiaoheihe.cn/app/bbs/';
          platform.target = '_blank';
          platform.rel = 'noopener noreferrer';
          card.append(platform);
        }
        card.append(action('已手动发布',()=>change('sent')),action('核实未发布，恢复草稿',()=>{if(confirm('已在平台核实没有发布？')) return change('unsent');}));
      } else card.append(action('删除记录',()=>{if(confirm('删除这条本地记录？')) return change('delete');}));
      $('communityRows').append(card);
    }
  }
  await load();
  if (current === session_id) $('communityPanel').showModal();
});
on('plans','click', async () => {
  const session_id = current;
  if (!session_id?.startsWith('agent:')) return;
  const panel = make('dialog'), list = make('div'), error = make('p');
  error.className = 'error';
  async function refresh() {
    const rows = await command('plans',{session_id});
    list.replaceChildren();
    if (!rows.length) list.append(make('p','当前任务还没有长期计划。'));
    for (const row of rows) {
      const next = row.enabled ? ` · 下次 ${new Date(row.due*1000).toLocaleString()}` : '';
      const change = async action => {
        if (action === 'delete' && !confirm(`删除这项计划？\n${row.task}`)) return;
        await command('change_plan',{session_id,id:row.id,action});
        await refresh();
      };
      const repeat = row.daily ? `每天 ${row.daily.time}（${row.daily.zone}）` : `每 ${row.minutes} 分钟`;
      list.append(group('entry',make('p',row.task),make('small',`${repeat} · ${row.status}${next}`),
        group('bar',action(row.enabled?'暂停':'恢复',()=>change(row.enabled?'pause':'resume')),action('删除',()=>change('delete')))));
    }
  }
  const add = action('新增计划',async () => {
    const task = window.prompt('让 Agent 定时做什么？');
    if (!task?.trim()) return;
    const minutes = Number(window.prompt('间隔分钟，至少 5：','1440'));
    if (!Number.isInteger(minutes) || minutes < 5 || minutes > 525600) throw Error('间隔应为 5 至 525600 分钟');
    const first = window.prompt('首次执行：输入等待分钟（0 表示立即到期），或本地日期时间（YYYY-MM-DD HH:mm）。留空使用重复间隔：','');
    if (first === null) return;
    await command('add_plan',{session_id,task:task.trim(),minutes,...planFirstRun(first,minutes)});
    await refresh();
  });
  const addDaily = action('新增每日计划',async () => {
    const task = window.prompt('让 Agent 每天做什么？');
    if (!task?.trim()) return;
    const time = window.prompt('当地时间（HH:mm）：','09:00');
    if (time === null) return;
    const zone = window.prompt('时区（例如 Asia/Shanghai）：', Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC');
    if (zone === null) return;
    await command('add_plan',{session_id,task:task.trim(),daily:{time:time.trim(),zone:zone.trim()}});
    await refresh();
  });
  const share = action('学习笔记共享', async () => {
    const {enabled} = await command('study_sharing', {session_id});
    if (!confirm(enabled ? '停止共享此任务的学习笔记？'
      : '允许同一人格的其他 Agent 任务按主题检索此任务的学习笔记？')) return;
    await command('study_sharing', {session_id,enabled:!enabled});
    notice(enabled ? '已停止共享' : '已开启学习笔记共享');
  });
  panel.append(group('bar',make('h2','长期计划'),add,addDaily,share,action('刷新',refresh),action('关闭',()=>panel.close())),
    make('small','每日计划按指定时区重复；下次执行时间以本机时区显示。若计划请求工具审批，请关闭此窗口后查看。'),error,list);
  await refresh();
  if (current !== session_id) return;
  document.body.append(panel);
  panel.onclose = () => panel.remove();
  panel.showModal();
});
function planFirstRun(input,minutes) {
  const value = input.trim();
  if (!value) return {delay:minutes};
  if (/^\d+$/.test(value)) {
    if (Number(value) > 525600) throw Error('首次等待应为 0 至 525600 分钟');
    return {delay:Number(value)};
  }
  const parts = /^([1-9]\d{3})-(\d{2})-(\d{2}) (\d{2}):(\d{2})$/.exec(value);
  if (!parts) throw Error('请输入等待分钟，或使用 YYYY-MM-DD HH:mm 格式');
  const [year,month,day,hour,minute] = parts.slice(1).map(Number);
  const date = new Date(year,month-1,day,hour,minute);
  const matches = d => d.getFullYear() === year && d.getMonth() === month-1 &&
    d.getDate() === day && d.getHours() === hour && d.getMinutes() === minute;
  if (!matches(date)) throw Error('日期无效或该时间在本地时区不存在');
  // Compare offset candidates on both sides of the local clock transition.
  const offset = date.getTimezoneOffset();
  for (const edge of [-86400000,86400000]) {
    const diff = new Date(+date+edge).getTimezoneOffset()-offset;
    if (diff && matches(new Date(+date+diff*60000))) throw Error('该时间在本地时区出现两次，请换一个时间');
  }
  return {first_at:date.getTime()/1000};
}
let decidingApproval = false;
let approvalEpoch = 0;
async function watchApproval() {
  const sessionId = current, activeTurn = turn, epoch = approvalEpoch;
  try {
    if (!sessionId || decidingApproval) return;
    const rows = await command('approvals');
    if (current !== sessionId || turn !== activeTurn || epoch !== approvalEpoch) return;
    const local = rows.filter(item => item.session_id === sessionId);
    const next = local.find(item => item.turn_id === activeTurn) ?? local[0];
    $('approval').hidden = !next;
    if (next?.id !== pending?.id) {
      $('approvalChoices').replaceChildren();
      $('detail').textContent = next ? `工具 ${next.name} 请求执行\n${next.detail}` : '';
      $('approvalInput').hidden = !next?.plugin;
      $('approvalInput').textContent = next?.plugin ? `提交给插件的内容（JSON 字符串）\n${JSON.stringify(next.plugin.input)}` : '';
      for (const permission of next?.permissions || []) {
        const label = make('label');
        const box = make('input');
        box.type = 'checkbox';
        box.value = permission;
        const text = permission === 'kv' ? '读写插件独立存储' : permission === 'config' ? '读取插件设置' : `联网访问 ${permission.slice(4)}`;
        label.append(box, document.createTextNode(text));
        $('approvalChoices').append(label);
      }
    }
    pending = next;
    $('allow').disabled = false;
  } catch (e) {
    $('allow').disabled = true;
    if (pending) notice(e.message);
  } finally {
    setTimeout(watchApproval, 900);
  }
}
watchApproval();
for (const id of ['allow','deny']) on(id,'click', async () => {
  if (!pending || pending.session_id !== current || decidingApproval) return;
  const approval = pending;
  decidingApproval = true;
  approvalEpoch++;
  pending = null;
  $('approval').hidden = true;
  const approved = id === 'allow' ? Array.from($('approvalChoices').querySelectorAll('input:checked'), el => el.value) : [];
  $('approvalChoices').replaceChildren();
  $('approvalInput').textContent = $('detail').textContent = '';
  try {
    await command('decide', {id:approval.id, allow:id === 'allow', approved});
  } finally {
    decidingApproval = false;
  }
});
async function receive(response, preview) {
  const reader = response.body.getReader(), decode = new TextDecoder();
  let buffer = '';
  try {
    while (true) {
      const {value,done} = await reader.read();
      if (done) throw Error('回复意外中断，请查看已提交的历史');
      buffer += decode.decode(value,{stream:true});
      const lines = buffer.split('\n');
      buffer = lines.pop();
      for (const line of lines) {
        const frame = JSON.parse(line);
        if (frame.error) throw Error(frame.error);
        if (frame.done) {
          renderMarkers(preview.body, frame.done.content);
          const usage = frame.done.usage || {};
          const parts = [`模型：${frame.done.model || '未知'}`];
          if (usage.input_tokens !== undefined) parts.push(`输入 ${usage.input_tokens}`);
          if (usage.output_tokens !== undefined) parts.push(`输出 ${usage.output_tokens}`);
          if (usage.cached_input_tokens !== undefined) parts.push(`缓存输入 ${usage.cached_input_tokens}`);
          if (usage.input_tokens === undefined && usage.output_tokens === undefined) parts.push('用量未知');
          if (frame.done.model_fallbacks?.length) {
            parts.push(`已切换：${frame.done.model_fallbacks.map(x => `${x.from}（${x.reason}）`).join('、')}`);
          }
          preview.meta.textContent = parts.join(' · ');
          preview.meta.hidden = false;
          if (frame.done.diary_warning) notice('对话已保存，日记整理未完成，请在记忆页重试');
          preview.note.textContent = frame.done.reasoning || '';
          preview.thought.hidden = !frame.done.reasoning;
          showTools(frame.done.tools || []);
          bottom();
          return;
        }
        if (frame.text === '\u001e') {
          preview.body.textContent = preview.note.textContent = '';
          preview.thought.hidden = true;
          continue;
        }
        if (frame.text) preview.body.append(frame.text);
        if (frame.reasoning) { preview.thought.hidden = false; preview.note.append(frame.reasoning); }
      }
      bottom();
    }
  } finally { await reader.cancel().catch(() => {}); }
}
function writing(active) {
  $('send').hidden = active;
  $('newAgent').disabled = active;
  $('stop').hidden = !active;
  $('stop').disabled = false;
  $('appendTurn').hidden = !active;
  $('text').placeholder = active ? '输入补充内容，Enter 追加到本轮' : '输入消息，Enter 发送，Shift + Enter 换行';
  for (const field of ['new','settings','model','older','memory','editSession','plans','profiles','trash','attach','plugins']) $(field).disabled = active;
  $('attachments').hidden = active;
  for (const button of $('sessions').children) button.disabled = active;
  $('state').textContent = active ? '正在生成…' : '';
}
let activeDraft, appendBusy = false;
on('composer','submit', async event => {
  const text = $('text').value.trim();
  if (loading || !text || !current || appendBusy) return;
  if (turn) {
    if (event.submitter !== $('appendTurn') || !activeDraft) return;
    const draft = activeDraft;
    appendBusy = true;
    $('text').readOnly = true;
    try {
      await command('append',{turn_id:turn,text});
      draft.text += '\n\n' + text;
      if (activeDraft === draft) {
        renderMarkers(draft.body,draft.text + draft.refs);
        $('text').value = '';
        $('state').textContent = '已追加，正在重新生成…';
      } else {
        if ($('text').value.trim() === text) $('text').value = '';
        if (draft.session === current && !turn) await history();
      }
    } finally {
      appendBusy = false;
      $('text').readOnly = false;
    }
    return;
  }
  if (event.submitter === $('appendTurn')) return;
  if (!snapshot.bindings.chat) return configure();
  const images = [...attachments.keys()];
  if (images.length && !window.confirm(`将 ${images.length} 张图片随本次消息发给聊天模型“${$('model').selectedOptions[0].text}”？`)) return;
  turn = crypto.randomUUID();
  writing(true);
  $('text').value = '';
  $('empty').hidden = true;
  const preview = message('assistant');
  const refs = images.map(id => `\n[[img:${id}]]`).join('');
  const user = message('user',text + refs);
  activeDraft = {text,refs,body:user.body,session:current};
  $('messages').append(user.card, preview.card);
  bottom();
  try {
    const response = await request('chat',{session_id:current,turn_id:turn,text,images,offset_seconds:-new Date().getTimezoneOffset()*60});
    await receive(response,preview);
    attachments.clear();
    drawAttachments();
    if (!before) await history().catch(() => notice('消息已发送，历史刷新失败'));
  } catch (error) {
    preview.card.remove();
    $('text').value = [activeDraft.text, $('text').value].filter(Boolean).join('\n\n');
    await history();
    throw error;
  } finally {
    activeDraft = null;
    turn = pending = null;
    $('approvalChoices').replaceChildren();
    $('approvalInput').textContent = $('detail').textContent = '';
    $('approval').hidden = true;
    writing(false);
    $('text').focus();
  }
});
$('text').onkeydown = e => {
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing && e.keyCode !== 229) {
    e.preventDefault();
    $('composer').requestSubmit($(turn ? 'appendTurn' : 'send'));
  }
};
on('stop','click', async () => {
  if (!turn) return;
  $('state').textContent = '正在停止…';
  await request('stop', {turn_id:turn});
});

function editConnection() {
  const p = providers.find(row => row.id === $('connection').value);
  $('name').value = p?.name || '';
  $('url').value = p?.base_url || '';
  $('timeout').value = p?.timeout_seconds || 60;
  $('enabled').checked = p?.enabled ?? true;
  $('key').value = '';
  $('key').type = 'password';
  $('key').disabled = $('clear').checked = $('reveal').checked = false;
  $('key').placeholder = p?.has_key ? '已加密保存，留空保留' : '无密钥可留空';
  $('clear').disabled = !p?.has_key;
  $('delete').hidden = !p;
}
function resetModels() {
  $('modelName').value = '';
  $('options').replaceChildren();
}
function bindingName(purpose) {
  const m = snapshot.models.find(row => row.id === snapshot.bindings[purpose]);
  if (!m) return '';
  return `${m.name} · ${providers.find(p => p.id === m.provider_id)?.name || ''}`;
}
function promote(purpose,id) {
  const rest = (snapshot.routes[purpose] || []).filter(item => item !== id);
  return command('bind',{purpose,model_ids:[id,...rest]});
}
function renderBinding() {
  const purpose = $('purpose').value;
  const ids = snapshot.routes[purpose] || [];
  const sorted = [...ids,...snapshot.models.map(m => m.id).filter(id => !ids.includes(id))];
  async function save(model_ids) {
    $('routeList').disabled = true;
    try { await command('bind',{purpose,model_ids}); await refresh(); }
    finally { $('routeList').disabled = false; renderBinding(); }
  }
  $('routeList').replaceChildren(...sorted.map(id => {
    const model = snapshot.models.find(m => m.id === id), i = ids.indexOf(id);
    const check = Object.assign(make('input'),{type:'checkbox',checked:i>=0});
    const label = make('label');
    label.append(check,(i<0?'':(i+1)+'. ')+model.name+' · '+(providers.find(p=>p.id===model.provider_id)?.name || ''));
    check.onchange = () => save(check.checked ? [...ids,id] : ids.filter(v=>v!==id)).catch(e=>notice(e.message));
    const row = group('row',label);
    function move(to) {
      const next = ids.slice();
      next.splice(i,1); next.splice(to,0,id);
      return save(next);
    }
    if (i>0) row.append(action('上移',()=>move(i-1)));
    if (i>=0 && i<ids.length-1) row.append(action('下移',()=>move(i+1)));
    return row;
  }));
  $('currentBinding').textContent = `当前绑定：${bindingName($('purpose').value) || '未绑定'}`;
  $('bind').textContent = `保存并用于${$('purpose').selectedOptions[0].text}`;
}
on('purpose','change',renderBinding);
function showReasoning() {
  const row = snapshot.models.find(m => m.id === $('reasonModel').value);
  $('profileTokens').value = row?.profile?.context_tokens ?? '';
  $('saveProfileTokens').disabled = $('profileTokens').disabled = !row;
  const options = row?.reasoning_compatibility;
  $('responseField').value = options?.response_field || '';
  $('requestField').value = options?.request_field || '';
  $('fillMissing').checked = options?.fill_missing === true;
  for (const name of ['reasonSave','reasonReset','responseField','requestField','fillMissing']) $(name).disabled = !row;
}
on('reasonModel','change',showReasoning);
on('saveProfileTokens','click',async () => {
  const row = snapshot.models.find(m=>m.id===$('reasonModel').value), field=$('profileTokens');
  if (!row || !field.reportValidity()) return;
  const profile={...row.profile};
  if (field.value) profile.context_tokens=field.valueAsNumber; else delete profile.context_tokens;
  const saved=await command('model_profile',{model_id:row.id,expected_revision:row.profile_revision,profile});
  row.profile=saved.profile; row.profile_revision=saved.revision;
  notice('已保存模型上下文');
});
for (const button of ['reasonSave','reasonReset']) on(button,'click',async () => {
  const row = snapshot.models.find(m => m.id === $('reasonModel').value);
  if (!row) return;
  const config = button === 'reasonReset' ? null : {response_field:$('responseField').value.trim(),
    request_field:$('requestField').value.trim(),fill_missing:$('fillMissing').checked};
  if (config?.fill_missing && !window.confirm('服务缺少思考内容时仍可能调用工具。确认启用补空？')) return;
  const result = await command('model_compatibility',{model_id:row.id,
    expected_revision:row.compatibility_revision,reasoning_compatibility:config});
  Object.assign(row,result);
  if ($('reasonModel').value === row.id) showReasoning();
  notice('已保存，从下一轮对话开始使用');
});
function configure(id = '') {
  renderBinding();
  select('reasonModel',snapshot.models,m => `${m.name} · ${providers.find(p => p.id === m.provider_id)?.name || ''}`);
  if (snapshot.bindings.chat) $('reasonModel').value = snapshot.bindings.chat;
  showReasoning();
  select('connection',[{name:'＋ 添加新连接',id:''},...providers]);
  $('connection').value = id;
  editConnection();
  select('source',providers.filter(p => p.enabled));
  if (providers.some(p => p.id === id && p.enabled)) $('source').value = id;
  resetModels();
  if (!$('config').open) $('config').showModal();
}
for (const id of ['setup','settings']) on(id,'click', async () => {
  configure();
  $('permission').disabled = true;
  const settings = await command('get_settings');
  $('permission').value = settings.permission;
  $('runtimeMode').value = settings.runtime_mode;
  $('permission').disabled = false;
  $('interactionControls').hidden = location.protocol !== 'http:' || location.hostname !== '127.0.0.1';
  if (!$('interactionControls').hidden) await interactionStatus();
});
async function interactionStatus() {
  const status = await command('interaction_status');
  if (status.running) {
    $('interactionTransport').value = status.transport;
    if (status.transport === 'reverse') $('interactionUrl').value = status.url;
  }
  $('interactionTransport').disabled = status.running;
  interactionFields();
  $('interactionState').textContent = status.running ? `${status.url} · ${status.connected ? '已连接' : status.transport === 'reverse' ? '正在连接或重试' : '等待 Agent'}` : '网关未启动';
  $('interactionStart').disabled = status.running || $('runtimeMode').value !== 'interaction';
  $('interactionStop').disabled = !status.running;
  $('interactionTunnel').hidden = !status.running || status.transport !== 'forward';
  if ($('interactionTunnel').dataset.gatewayUrl !== status.url) {
    $('tunnelResult').hidden = true;
    $('interactionTunnel').dataset.gatewayUrl = status.url ?? '';
  }
}
function interactionFields() {
  const reverse = $('interactionTransport').value === 'reverse';
  $('interactionPortRow').hidden = reverse;
  $('interactionUrlRow').hidden = !reverse;
  $('interactionStart').textContent = reverse ? '连接电脑端 Agent' : '启动网关';
}
on('interactionTransport', 'change', interactionFields);
for (const id of ['tunnelHost','tunnelUser','tunnelSshPort','tunnelRelayPort']) {
  on(id, 'input', () => { $('tunnelResult').hidden = true; });
}
for (const [button, field] of [['copyTunnelPublish','tunnelPublish'],['copyTunnelConnect','tunnelConnect'],['copyTunnelUrl','tunnelUrl']]) {
  on(button, 'click', async () => {
    try { await navigator.clipboard.writeText($(field).value); notice('已复制'); }
    catch { $(field).focus(); $(field).select(); notice('已选中，请手动复制'); }
  });
}
on('tunnelGenerate', 'click', async () => {
  const button = $('tunnelGenerate');
  const fields = ['tunnelHost','tunnelUser','tunnelSshPort','tunnelRelayPort'].map($);
  const gateway = $('interactionTunnel').dataset.gatewayUrl;
  button.disabled = true;
  fields.forEach(field => { field.disabled = true; });
  $('tunnelResult').hidden = true;
  try {
    const [host,user,ssh,relay] = fields.map(field => field.value);
    const data = await command('interaction_tunnel', {host,user,ssh_port:Number(ssh),relay_port:Number(relay)});
    if (gateway !== $('interactionTunnel').dataset.gatewayUrl) return;
    $('tunnelPublish').value = data.publish;
    $('tunnelConnect').value = data.connect;
    $('tunnelUrl').value = data.url;
    $('tunnelResult').hidden = false;
  } finally {
    button.disabled = false;
    fields.forEach(field => { field.disabled = false; });
  }
});
on('runtimeMode', 'change', async () => {
  $('runtimeMode').disabled = true;
  try { await command('runtime_mode', {runtime_mode:$('runtimeMode').value}); }
  finally {
    $('runtimeMode').disabled = false;
    $('runtimeMode').value = (await command('get_settings')).runtime_mode;
    await interactionStatus();
  }
});
on('interactionStart', 'click', async () => {
  const token = $('interactionToken').value;
  $('interactionToken').value = '';
  if ($('interactionTransport').value === 'reverse') {
    await command('interaction_reverse_start', {url:$('interactionUrl').value.trim(), token});
  } else {
    await command('interaction_start', {port:Number($('interactionPort').value), token});
  }
  await interactionStatus();
});
on('interactionStop', 'click', async () => { await command('interaction_stop'); await interactionStatus(); });
on('interactionRefresh', 'click', interactionStatus);
on('permission','change', async () => {
  const permission = $('permission').value;
  $('permission').disabled = true;
  try {
    if (permission !== 'full' || window.confirm('完整权限允许直接写入会话事实。聊天中的第三方插件仍须逐次确认。是否继续？')) {
      await command('save_settings', {permission});
    }
  } finally {
    $('permission').value = (await command('get_settings')).permission;
    $('permission').disabled = false;
  }
});
$('config').onclose = () => { $('key').value = ''; };
on('connection','change', editConnection);
on('source','change', resetModels);
on('reveal','change', () => { $('key').type = $('reveal').checked ? 'text' : 'password'; });
on('clear','change', () => { $('key').value = ''; $('key').disabled = $('clear').checked; });
on('connectionForm','submit', async () => {
  const existing = providers.find(p => p.id === $('connection').value);
  const id = existing?.id || crypto.randomUUID();
  const key = $('key').value;
  $('key').value = '';
  await connection('save', {id,revision:existing?.revision || 0,name:$('name').value.trim(),base_url:$('url').value.trim(),
    enabled:$('enabled').checked,timeout_seconds:Number($('timeout').value),key,clear:$('clear').checked});
  await refresh();
  configure(id);
  notice('连接已保存');
});
on('delete','click', async () => {
  const p = providers.find(item => item.id === $('connection').value);
  if (!p || !window.confirm(`删除连接“${p.name}”及其关联的模型与密钥？`)) return;
  await connection('delete',{id:p.id,revision:p.revision});
  await refresh();
  configure();
});
function modelFields(requireName = true) {
  const provider_id = $('source').value, name = $('modelName').value.trim();
  if (!provider_id) throw Error('请先保存并启用连接');
  if (requireName && !name) throw Error('请先输入模型名称');
  return {provider_id,name};
}
on('fetch','click', async () => {
  const {provider_id} = modelFields(false);
  const list = await command('remote_models',{provider_id});
  if ($('source').value !== provider_id) return;
  $('options').replaceChildren(...list.map(name => new Option(name,name)));
  $('modelName').value = list[0] || '';
  $('modelName').focus();
  notice(`获取到 ${list.length} 个模型，亦可手动填写`);
});
on('probe','click', async () => {
  if ($('purpose').value === 'tts') {
    const row = await command('probe',{...modelFields(),purpose:'tts'});
    return previewMedia(row.id);
  }
  await command('probe',modelFields());
  notice('模型连接测试成功');
});
on('modelForm','submit', async () => {
  const purpose = $('purpose').value;
  const {id} = await command('put_model',modelFields());
  await promote(purpose,id);
  await refresh();
  $('config').close();
  $('text').focus();
});
const logKinds = {
  service:'服务初始化',chat:'对话',model:'模型',channel:'渠道',settings:'设置',tool:'工具',
  speech:'语音合成',speech_config:'语音配置',speech_access:'语音授权',
  speech_network:'语音服务与网络',speech_audio:'音频处理与保存'
};
for (const [kind, name] of Object.entries(logKinds)) $('logKind').add(new Option(name, kind));
let diagnosticReport, diagnosticRequest = 0;
function filteredLogs() {
  const kind = $('logKind').value, failures = $('logFailures').checked;
  return diagnosticReport.logs.filter(row => (!kind || row.kind === kind) && (!failures || !row.ok));
}
function renderLogs() {
  if (!diagnosticReport) return;
  const rows = filteredLogs(), {days,limit} = diagnosticReport.retention;
  $('logCount').textContent = diagnosticReport.log_state === 'unavailable'
    ? '日志暂不可读，仍可下载统计信息。'
    : `近 ${days} 天内最新 ${limit} 条事件中，符合条件的有 ${rows.length} 条`;
  const format = new Intl.DateTimeFormat('zh-CN',{dateStyle:'short',timeStyle:'short'});
  $('logEntries').replaceChildren(...rows.map(row => {
    const item = make('div');
    item.className = row.ok ? 'bar' : 'bar failed';
    item.append(make('time',format.format(row.minute * 60000)),make('span',logKinds[row.kind]),
      make('span',row.ok ? '成功' : '未成功'));
    return item;
  }));
  $('logEntries').scrollTop = 0;
}
function clearDiagnostics() {
  diagnosticRequest++;
  diagnosticReport = null;
  $('downloadDiagnostics').disabled = true;
  $('diagnosticSummary').textContent = $('logCount').textContent = '';
  $('logEntries').replaceChildren();
}
async function loadDiagnostics() {
  clearDiagnostics();
  const id = diagnosticRequest;
  $('diagnosticSummary').textContent = '正在读取本机统计…';
  try {
    const report = await command('diagnostics');
    if (id !== diagnosticRequest || !$('diagnosticPanel').open) return;
    const {version,os,arch,storage} = report;
    $('diagnosticSummary').textContent = `v${version} · ${os} / ${arch} · 数据库版本 ${storage.schema}`
      + (storage.counts ? ` · ${storage.counts.sessions} 个会话 · ${storage.counts.messages} 条消息` : ' · 数据库版本不匹配');
    diagnosticReport = report;
    renderLogs();
    $('downloadDiagnostics').disabled = false;
  } catch (err) {
    if (id !== diagnosticRequest) return;
    clearDiagnostics();
    throw err;
  }
}
on('diagnostics','click', () => {
  $('diagnosticPanel').showModal();
  return loadDiagnostics();
});
$('diagnosticPanel').onclose = clearDiagnostics;
on('reloadDiagnostics','click',loadDiagnostics);
on('logKind','change',renderLogs);
on('logFailures','change',renderLogs);
on('downloadDiagnostics','click', () => {
  if (!diagnosticReport) return;
  const data = {...diagnosticReport, logs:filteredLogs()};
  const blob = new Blob([JSON.stringify(data,null,2)],{type:'application/json'});
  const link = make('a');
  link.href = URL.createObjectURL(blob);
  link.download = 'orca-diagnostics.json';
  document.body.append(link);
  try { link.click(); }
  finally {
    link.remove();
    setTimeout(() => URL.revokeObjectURL(link.href),30000);
  }
});

let channelTimer, channelBusy = false;
function channelMode() {
  const reverse = $('direction').value === 'reverse';
  $('port').disabled = $('reverse').hidden = !reverse;
  $('endpoint').disabled = $('forward').hidden = reverse;
  $('listen').textContent = `仅监听 ws://127.0.0.1:${$('port').value}/ws`;
}
on('direction','change',channelMode);
on('port','input',channelMode);
const groupReplyKey = 'orca.qqGroupReply';
function loadGroupReply() {
  try {
    const saved = JSON.parse(localStorage.getItem(groupReplyKey) || '{}');
    $('groupSwitch').checked = saved.enabled === true;
    $('groups').value = typeof saved.groups === 'string' ? saved.groups : '';
    $('groupNames').value = typeof saved.names === 'string' ? saved.names : '';
  } catch (_) {
    $('groupSwitch').checked = false;
  }
  $('groupBox').hidden = !$('groupSwitch').checked;
}
function saveGroupReply() {
  $('groupBox').hidden = !$('groupSwitch').checked;
  localStorage.setItem(groupReplyKey, JSON.stringify({
    enabled:$('groupSwitch').checked, groups:$('groups').value, names:$('groupNames').value,
  }));
}
loadGroupReply();
on('groupSwitch','change',saveGroupReply);
on('groups','input',saveGroupReply);
on('groupNames','input',saveGroupReply);
function renderChannel(s) {
  const mode = s.mode === 'reverse' ? '反向监听' : '正向连接';
  $('botState').textContent = s.connected ? `${mode} · 已连接机器人 ${s.botId}` : s.running ? `${mode} · 等待连接` : '已停止';
  if (s.running) $('botState').textContent += s.voiceReplies ? ' · 语音回复' : ' · 文字回复';
  $('channelError').textContent = s.error || '';
  $('channelLive').hidden = !s.running;
  $('channelForm').hidden = s.running;
  $('receipts').replaceChildren(...s.receipts.map(receipt => {
    const line = make('div');
    line.className = 'bar';
    const status = {sent:'已送达',generated_failure:'生成失败',delivery_failure:'投递失败',uncertain:'结果未知',pending:'处理中'}[receipt.status] || receipt.status;
    line.append(make('span', `#${receipt.deliveryId} · ${status} · ${receipt.reason}`));
    if (receipt.retryable && s.connected) {
      const retry = make('button','仅重发');
      retry.onclick = () => updateChannel('channel_retry', {deliveryId:receipt.deliveryId});
      line.append(retry);
    }
    return line;
  }));
  if (!s.receipts.length) $('receipts').textContent = '暂无投递记录';
}
async function updateChannel(op = 'channel_status', fields = {}) {
  if (channelBusy || !$('channel').open) return;
  clearTimeout(channelTimer);
  channelBusy = true;
  const buttons = $('channel').querySelectorAll('button:not([data-close])');
  buttons.forEach(button => { button.disabled = true; });
  try {
    const data = await request('channel',{op,...fields});
    if (!$('channel').open) return;
    renderChannel(data);
    if (data.running) channelTimer = setTimeout(() => updateChannel(),2000);
  } catch (e) {
    if ($('channel').open) notice(e.message);
  } finally {
    channelBusy = false;
    buttons.forEach(button => { button.disabled = false; });
  }
}
$('channel').onclose = () => {
  clearTimeout(channelTimer);
  $('access').value = '';
};
on('reloadChannel','click', () => updateChannel());
on('stopChannel','click', () => updateChannel('channel_stop'));
on('openChannels','click', async () => {
  $('config').close();
  $('channel').showModal();
  channelMode();
  await updateChannel();
});
on('channelForm','submit', async () => {
  const ids = input => $(input).value.split(/[，,\s]+/).filter(Boolean);
  const accessToken = $('access').value;
  $('access').value = '';
  const replyGroups = $('groupSwitch').checked;
  const voiceReplies = $('voiceReplies').checked;
  $('voiceReplies').checked = false;
  await updateChannel('channel_start', {
    voiceReplies,
    mode:$('direction').value, wsUrl:$('endpoint').value.trim(),
    listenPort:$('port').disabled ? 0 : Number($('port').value), accessToken,
    allowedUsers:ids('users'), replyGroups, groupAllowList:replyGroups ? ids('groups') : [],
    groupMentionNames:replyGroups ? $('groupNames').value.split(/[,，]/).map(s => s.trim()).filter(Boolean) : [],
  });
});
let memoryVersion = 0, editingFact, diaryRevision, searchQuery, searchOffset;
const memoryLayerHelp = {
  facts: '保存偏好和约定。普通聊天按当前消息召回相关事实，直接命中优先，最多补充两条一跳关联事实。',
  diary: '每日摘要跳过明确的编程、办公请求和 Agent 任务。日记由模型另行整理，已有摘要不会自动重筛。',
  search: '检索本会话的聊天原文。自动摘要过滤不会删除原文。',
};
function memoryTab(tab) {
  $('memoryLayerHelp').textContent = memoryLayerHelp[tab];
  memoryVersion++;
  for (const key of ['search','facts','diary']) {
    $(key + 'Pane').hidden = tab !== key;
    $(key + 'Tab').setAttribute('aria-pressed',String(tab === key));
  }
  if (tab === 'facts') return loadFacts();
  if (tab === 'diary') return loadDiary();
  $('query').focus();
}
on('memory','click', () => {
  $('memoryTitle').textContent = `记忆 · ${activeSession().title}`;
  $('query').value = '';
  $('matches').replaceChildren();
  $('moreMatches').hidden = true;
  $('memoryPanel').showModal();
  return memoryTab('facts');
});
on('memoryPersona','click', () => {
  $('memoryPanel').close();
  chooseProfile(activeSession().persona_id);
  $('profilePanel').showModal();
});
$('memoryPanel').onclose = () => { memoryVersion++; };
for (const tab of ['search','facts','diary']) on(tab + 'Tab','click', () => memoryTab(tab));
function source(seq) {
  const sid = current, area = make('p');
  return group('source',action(`查看原文 #${seq}`,async button => {
    if (area.hasChildNodes()) {
      area.hidden = !area.hidden;
    } else {
      const [item] = await command('history',{session_id:sid,limit:1,before:seq+1});
      if (item?.seq !== seq) throw Error('原消息已不可见');
      renderMarkers(area,item.text);
    }
    button.textContent = `${area.hidden ? '查看' : '收起'}原文 #${seq}`;
  }), area);
}
async function searchMessages(more) {
  const query = more ? searchQuery : $('query').value.trim();
  if (!query) throw Error('请输入检索内容');
  const version = ++memoryVersion, offset = more ? searchOffset : 0, session_id = current;
  const rows = await command('search',{session_id,query,offset,limit:pageSize});
  if (version !== memoryVersion) return;
  searchQuery = query;
  searchOffset = offset + rows.length;
  if (!more) $('matches').replaceChildren();
  for (const row of rows) {
    const label = () => row.pinned ? '取消置顶' : '置顶';
    const pin = action(label(),async button => {
      await command('pin',{session_id,seq:row.seq,pinned:!row.pinned});
      row.pinned = !row.pinned;
      button.textContent = label();
    });
    const info = `${row.role === 'user' ? '你' : '助手'} · ${row.ts}`;
    $('matches').append(group('entry',group('bar',make('small',info),pin),make('p',row.text),source(row.seq)));
  }
  if (!rows.length) $('matches').append(make('p',more ? '没有更多结果' : '没有匹配的消息'));
  $('moreMatches').hidden = rows.length < pageSize || searchOffset > 10000;
}
on('searchForm','submit', () => searchMessages(false));
on('moreMatches','click', () => searchMessages(true));
function editFact(fact) {
  editingFact = fact;
  $('factText').value = fact?.text || '';
  $('shared').checked = Boolean(fact?.shared);
  $('shared').disabled = Boolean(fact);
  $('saveFact').textContent = fact ? '保存修改' : '添加事实';
  $('cancelFact').hidden = !fact;
  if (fact) $('factText').focus();
}
async function loadFacts() {
  const version = ++memoryVersion, session_id = current;
  editFact(null);
  $('factRows').replaceChildren();
  $('factQuota').textContent = '正在读取…';
  const rows = await command('facts',{session_id});
  if (version !== memoryVersion) return;
  const used = rows.reduce((n,row) => n + (row.shared ? 0 : [...row.text].length),0);
  $('factQuota').textContent = `会话独立事实已使用 ${used} / 100 个字符。共享事实可供所有会话使用。`;
  for (const row of rows) {
    const versions = make('div'), {id,revision} = row;
    const scope = row.shared ? '共享' : '当前会话';
    const history = action('版本记录',async () => {
      const old = await command('fact_history',{session_id,id});
      versions.replaceChildren(...old.map(v => group('entry',make('small',`第 ${v.revision} 版 · ${v.updated_at}`), make('p',v.text))));
      if (!old.length) versions.textContent = '没有旧版本';
    });
    const remove = action('删除',async () => {
      if (!window.confirm(`确认删除这条${scope}事实？`)) return;
      await command('delete_fact',{session_id,id,revision});
      if (version === memoryVersion) await loadFacts();
    },'danger');
    $('factRows').append(group('entry',make('small',`${scope} · 第 ${revision} 版`), make('p',row.text),
      group('row',action('编辑',() => editFact(row)),history,remove),versions));
  }
}
on('cancelFact','click', () => editFact(null));
on('factForm','submit', async () => {
  const text = $('factText').value.trim(), shared = $('shared').checked, version = memoryVersion;
  if (!text) throw Error('请填写事实内容');
  if (shared && !window.confirm('这条事实可在各个应用内会话中按相关性召回，确认保存？')) return;
  await command('put_fact',{session_id:current,id:editingFact?.id,revision:editingFact?.revision || 0,text,shared});
  if (version === memoryVersion) await loadFacts();
});
on('saveMemoryLimits', 'click', async () => {
  const fields = ['contextTokens', 'sharedLines', 'recallTokens'].map(id => $(id));
  if (!fields.every(input => input.reportValidity())) return;
  const [context_tokens, facts_max_lines, recall_tokens] = fields.map(input => input.valueAsNumber);
  const version = memoryVersion;
  $('memoryLimits').disabled = true;
  $('autoDiary').disabled = true;
  $('memoryNotice').textContent = '';
  try {
    const saved = await command('memory_settings', {context_tokens, facts_max_lines, recall_tokens, revision:diaryRevision});
    if (version !== memoryVersion) return;
    diaryRevision = saved.revision;
    $('memoryNotice').textContent = '已保存，下轮对话生效。';
  } catch (error) {
    if (version === memoryVersion) $('memoryNotice').textContent = '未保存。请重新打开日记页，核对最新设置。';
    throw error;
  } finally {
    if (version === memoryVersion) {
      $('memoryLimits').disabled = false;
      $('autoDiary').disabled = false;
    }
  }
});
const ownerFields = {qq:'主人 QQ 号',wechat:'微信号',bilibili_uid:'哔哩哔哩 UID',phone:'手机号',address:'住址',birthday:'生日（YYYY-MM-DD）'};
let peopleRevision;
for (const [key,label] of Object.entries(ownerFields)) {
  const el=make('label',label);
  el.append(Object.assign(make('input'),{id:'owner_'+key,autoComplete:'off',maxLength:key==='address'?256:80}));
  $('ownerFields').append(el);
}
on('savePeople','click',async () => {
  const owner=Object.fromEntries(Object.keys(ownerFields).map(k=>[k,$('owner_'+k).value.trim()]));
  const qq_allowlist=[...new Set($('rememberQQ').value.split(/[,，、\s]+/).filter(Boolean))];
  if (qq_allowlist.some(id=>!(/^[1-9]\d*$/).test(id))) throw Error('请用逗号分隔 QQ 号');
  await command('save_people',{owner,qq_allowlist,qq_paused:$('pauseQQ').checked,qq_transient:$('transientQQ').checked,
    owner_chat_memory:$('ownerChatMemory').checked,enabled:$('autoPeople').checked,share_owner:$('shareOwner').checked,revision:peopleRevision});
  await loadDiary(); notice('已保存人物设置');
});
async function loadDiary() {
  const version = ++memoryVersion;
  $('memoryLimits').disabled = true;
  $('memoryNotice').textContent = '';
  $('autoDiary').disabled = true;
  $('diaryRows').textContent = '正在读取…';
  $('people').disabled=true;
  const [rows,settings,cfg,daily] = await Promise.all([command('diaries',{session_id:current}),command('get_settings'),command('get_people'),command('daily_memories',{session_id:current})]);
  if (version !== memoryVersion) return;
  peopleRevision=cfg.revision;
  for (const key of Object.keys(ownerFields)) $('owner_'+key).value=cfg.owner[key] || '';
  $('rememberQQ').value=cfg.qq_allowlist.join(', ');
  $('pauseQQ').checked=cfg.qq_paused; $('transientQQ').checked=cfg.qq_transient;
  $('ownerChatMemory').checked=cfg.owner_chat_memory;
  $('autoPeople').checked=cfg.enabled; $('shareOwner').checked=cfg.share_owner; $('people').disabled=false;
  $('dailyRows').replaceChildren(...daily.map(d=>{
    const refs=make('details');
    refs.append(make('summary','查看摘要来源（最近 64 条）'),...d.seqs.map(source));
    return group('entry',make('strong',d.date+' · '+(d.person==='app'?'应用主人':'QQ '+d.person)+(d.compressed?' · 已压缩':' · 当日记忆')),make('p',d.body),refs);
  }));
  if (!daily.length) $('dailyRows').textContent='暂无人物记忆';
  if (version !== memoryVersion) return;
  diaryRevision = settings.revision;
  $('contextTokens').value = settings.context_tokens;
  $('sharedLines').value = settings.facts_max_lines;
  $('recallTokens').value = settings.recall_tokens;
  $('memoryLimits').disabled = false;
  $('autoDiary').checked = settings.auto_diary;
  $('autoDiary').disabled = false;
  $('diaryRows').replaceChildren(...rows.map(row => {
    const refs = make('details');
    refs.append(make('summary',`来源 #${row.first_seq} 至 #${row.last_seq}`),...row.seqs.map(source));
    return group('entry',make('p',row.body),refs);
  }));
  if (!rows.length) $('diaryRows').textContent = '暂无日记';
}
function confirmDiary(auto) {
  const name = bindingName('diary') || (snapshot.models.length === 1 ? snapshot.models[0].name : '');
  if (!name) throw Error('请先在连接与模型中绑定日记模型');
  return window.confirm(`${auto ? '自动将各会话较早的对话' : '将当前会话较早的对话'}发给“${name}”整理为日记？可能产生模型费用。`);
}
on('autoDiary','change', async () => {
  const auto_diary = $('autoDiary').checked, version = memoryVersion;
  $('autoDiary').disabled = true;
  try {
    if (!auto_diary || confirmDiary(true)) await command('diary_settings',{auto_diary,revision:diaryRevision,confirmed:true});
  } finally { if (version === memoryVersion) await loadDiary(); }
});
on('retryDiary','click', async () => {
  if (!confirmDiary(false)) return;
  const version = memoryVersion;
  await command('diary_retry',{session_id:current,confirmed:true});
  if (version === memoryVersion) await loadDiary();
});

const attachments = new Map(), MiB = 1024 * 1024;
const filename = id => id.split('/').pop();
let previewURL, previewVersion = 0, mediaVersion = 0, mediaOffset, selectedImage;
function renderMarkers(body, text) {
  const marker = /\[\[(img|voice):(media\/[a-zA-Z0-9_./-]{1,310})\]\]/g;
  let offset = 0, count = 0;
  body.replaceChildren();
  for (const match of text.matchAll(marker)) {
    if (++count > 32) break;
    body.append(text.slice(offset,match.index), action(match[1] === 'img' ? '查看图片' : '播放语音',() => previewMedia(match[2])));
    offset = match.index + match[0].length;
  }
  body.append(text.slice(offset));
}
function clearPreview() {
  previewVersion++;
  $('previewBody').replaceChildren();
  if (previewURL) URL.revokeObjectURL(previewURL);
  previewURL = null;
}
$('previewPanel').onclose = clearPreview;
async function previewMedia(id) {
  clearPreview();
  const version = previewVersion;
  $('previewBody').textContent = '正在读取…';
  $('previewPanel').showModal();
  try {
    const {mime,data} = await command('media_open',{id});
    if (version !== previewVersion || !$('previewPanel').open) return;
    if (!data || !['image/png','image/jpeg','image/webp','image/gif','audio/wav','audio/ogg','audio/mpeg'].includes(mime)) throw Error('暂不支持此格式');
    const bytes = atob(data), array = new Uint8Array(bytes.length);
    for (let i = 0; i < bytes.length; i++) array[i] = bytes.charCodeAt(i);
    previewURL = URL.createObjectURL(new Blob([array],{type:mime}));
    const audio = mime.startsWith('audio/'), view = make(audio ? 'audio' : 'img');
    if (audio) view.controls = true;
    else view.alt = filename(id);
    view.src = previewURL;
    const link = make('a','保存到本机');
    link.download = filename(id);
    link.href = previewURL;
    $('previewBody').replaceChildren(view,link);
  } catch (err) {
    if (version === previewVersion) $('previewBody').textContent = err.message;
  }
}
async function upload(encoded, op, fields, active) {
  let upload, offset = 0;
  try {
    while (offset < encoded.length) {
      if (!active()) throw Error('上传已取消');
      const data = encoded.slice(offset,offset + 96 * 1024);
      const part = await command('upload_part',{upload,offset,total:encoded.length,data});
      upload = part.upload;
      offset = part.offset;
    }
    if (!active()) throw Error('上传已取消');
    return await command(op,{...fields,upload});
  } catch (error) {
    if (upload) await command('upload_cancel',{upload}).catch(() => {});
    throw error;
  }
}
function drawAttachments() {
  $('attachments').replaceChildren(...[...attachments.keys()].map((id,index) => group('bar',
    action(`图片 ${index+1}`,() => previewMedia(id)),action('移除',() => { attachments.delete(id); drawAttachments(); }))));
}
function attachImage(row) {
  if (turn) throw Error('请等待当前回复结束');
  if (!attachments.has(row.id)) {
    const total = [...attachments.values()].reduce((n,size) => n+size,row.bytes);
    if (attachments.size >= 16 || total > 16 * MiB) throw Error('每轮最多 16 张图片，合计不超过 16 MiB');
    attachments.set(row.id,row.bytes);
    drawAttachments();
  }
  $('mediaPanel').close();
  $('text').focus();
}
function mediaRow(row) {
  const kind = {voice:'语音',generated:'绘图',upload:'上传'}[row.kind];
  const info = `${kind} · ${new Date(row.time).toLocaleString()} · ${Math.ceil(row.bytes/1024)} KiB`;
  const actions = group('row',action('预览', () => previewMedia(row.id)));
  if (row.kind !== 'voice') {
    actions.append(action('QQ 表情包', async () => {
      const saved = (await command('stickers')).items.find(item => item.media === row.id);
      if (saved) {
        if (!confirm(`停止自动发送「${saved.label}」并取消收藏？`)) return;
        await command('remove_sticker',{id:saved.id});
        notice('已取消收藏');
      } else {
        const label = prompt('收藏后，Agent 可向所有已启用的 QQ 私聊和群聊自动发送此图。输入表情名称（如 开心，最多 16 字）确认：');
        if (!label?.trim()) return;
        await command('add_sticker',{media:row.id,label:label.trim()});
        notice('已收藏为 QQ 表情包');
      }
    }));
    actions.append(action('识图',() => {
      selectedImage = row.id;
      $('mediaTools').open = true;
      $('mediaKind').value = 'vision';
      mediaMode();
      $('mediaText').focus();
    }),action('附到消息',() => attachImage(row)));
  }
  return group('entry row',group('fileInfo',make('p',info),make('small',filename(row.id))),actions);
}
async function loadMedia(more = false) {
  const version = ++mediaVersion, offset = more ? mediaOffset : 0;
  const page = await command('media_list',{offset});
  if (version !== mediaVersion) return;
  if (!more) $('mediaRows').replaceChildren();
  $('mediaRows').append(...page.items.map(mediaRow));
  mediaOffset = offset + page.items.length;
  $('moreMedia').hidden = mediaOffset >= page.total;
  $('mediaStatus').textContent = `已显示 ${mediaOffset} / ${page.total} 项`;
}
function mediaMode() {
  const kind = $('mediaKind').value;
  $('visionChoice').hidden = kind !== 'vision';
  $('visionChoice').textContent = selectedImage ? `已选图片 ${filename(selectedImage)}` : '请在下方选择一张图片';
  $('sizeField').hidden = kind !== 'image';
  $('voiceField').hidden = kind !== 'tts';
  $('mediaText').maxLength = kind === 'tts' ? 2000 : 4000;
  $('mediaResult').textContent = '';
}
let mediaVisit = 0;
for (const id of ['attach']) on(id,'click', async () => {
  mediaVisit++;
  selectedImage = null;
  $('imageForm').reset();
  $('mediaForm').reset();
  $('mediaTools').open = false;
  $('addAfterImport').checked = id === 'attach';
  $('mediaPanel').showModal();
  $('mediaRows').replaceChildren();
  $('mediaStatus').textContent = '读取媒体库…';
  $('moreMedia').hidden = true;
  mediaMode();
  await loadMedia();
});
$('mediaPanel').onclose = () => {
  mediaVersion++; mediaVisit++; $('imageFile').value = '';
  $('webTools').open = false;
  $('webForm').reset();
  webMode();
};
let webVersion = 0;
function webMode(input = '') {
  webVersion++;
  const kind = $('webKind').value;
  const search = kind === 'search', read = kind === 'read';
  $('webPrompt').textContent = search ? '关键词' : read ? '网页链接' : '公网图片链接（HTTPS）';
  $('webInput').type = search ? 'text' : 'url';
  $('webInput').maxLength = search ? 500 : 8192;
  $('webInput').value = input;
  $('webQuestion').value = '';
  $('webCountBox').hidden = $('webCount').disabled = !search;
  $('webLengthBox').hidden = $('webLength').disabled = !read;
  $('webQuestionBox').hidden = $('webQuestion').disabled = kind !== 'vision';
  $('webHint').textContent = search ? '关键词会发送到必应。结果中的网页不会自动打开。' : read ?
    '只提取静态正文，不运行脚本。不会把正文发送给模型。' : '将下载图片并把图片和问题发送给识图模型。';
  $('webOutput').replaceChildren();
}
on('webKind', 'change', () => webMode());
on('webForm', 'submit', async () => {
  const input = $('webInput').value.trim(), kind = $('webKind').value;
  const output = $('webOutput'), version = ++webVersion;
  output.replaceChildren();
  if (!input) throw Error('请输入关键词或网页地址');
  if (kind !== 'search' && !/^https?:\/\//i.test(input)) throw Error('请填写完整的公网链接');
  const question = $('webQuestion').value.trim();
  if (kind === 'vision') {
    if (!input.startsWith('https://')) throw Error('图片地址必须以 https:// 开头');
    const name = bindingName('vision') || (snapshot.models.length === 1 ? snapshot.models[0].name : '');
    if (!name) throw Error('请先绑定识图模型');
    if (!confirm(`下载这张图片并交给 ${name} 识别？\n${input}\n${question || '请描述这张图片中的内容。'}`)) return;
  }
  output.textContent = '正在请求…';
  try {
    const result = kind === 'search' ? await command('media_search', {text:input,count:$('webCount').valueAsNumber,confirmed:true}) :
      kind === 'read' ? await command('media_read', {url:input,max_chars:$('webLength').valueAsNumber,confirmed:true}) :
      await command('remote_vision', {url:input,text:question,confirmed:true});
    if (version !== webVersion || !$('mediaPanel').open) return;
    output.replaceChildren();
    if (kind === 'search') {
      output.append(make('small', `${result.items.length} 条结果 · 选择链接后需再次确认读取`));
      for (const item of result.items) {
        const card = make('article');
        card.append(make('strong', item.title), make('p', item.url), make('p', item.snippet),
          action('选用此链接', () => {
            $('webKind').value = 'read';
            webMode(item.url);
            $('webInput').focus();
          }));
        output.append(card);
      }
    } else {
      output.append(make('strong', result.title || (kind === 'vision' ? '识别结果' : '网页正文')),
        make('p', input), make('pre', result.text));
      if (result.truncated) output.append(make('small', '正文已按字数或下载上限截断。'));
    }
  } catch (err) {
    if (version === webVersion) output.textContent = err.message || '请求失败，请检查网络。';
  }
});
on('mediaKind','change', mediaMode);
on('reloadMedia','click', () => loadMedia());
on('moreMedia','click', () => loadMedia(true));
on('imageForm','submit', async () => {
  const file = $('imageFile').files[0], visit = mediaVisit, add = $('addAfterImport').checked;
  if (!file?.size || file.size > 4 * MiB) throw Error('请选择不超过 4 MiB 的图片');
  const session = /^[a-zA-Z0-9_-]{1,80}$/.test(current) ? current : 'local';
  const encoded = await new Promise((resolve,reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result.split(',')[1]);
    reader.onerror = () => reject(Error('无法读取图片'));
    reader.readAsDataURL(file);
  });
  const row = await upload(encoded,'media_import',{session,mime:file.type},() => visit === mediaVisit);
  if (visit !== mediaVisit) return;
  $('imageFile').value = '';
  if (add) attachImage(row);
  else await loadMedia();
});
on('mediaForm','submit', async () => {
  const kind = $('mediaKind').value, text = $('mediaText').value.trim(), visit = mediaVisit;
  const name = bindingName(kind) || (snapshot.models.length === 1 ? snapshot.models[0].name : '');
  if (!name) throw Error('请先在连接与模型中绑定对应用途的模型');
  if (!text || (kind === 'tts' && text.length > 2000)) throw Error('请检查输入内容，语音合成最多 2000 字');
  if (kind === 'vision' && !selectedImage) throw Error('请先选择图片');
  if (!window.confirm(`将${kind === 'vision' ? '所选图片和' : ''}文字发给“${name}”进行${$('mediaKind').selectedOptions[0].text}？可能产生模型费用。`)) return;
  const fields = kind === 'vision' ? {id:selectedImage} : kind === 'image' ? {size:$('imageSize').value} : {voice:$('voice').value.trim()};
  $('mediaResult').textContent = '';
  const result = await command('media_' + kind,{...fields,text,confirmed:true});
  if (visit !== mediaVisit) return;
  if (kind === 'vision') $('mediaResult').textContent = result.text;
  else {
    $('mediaResult').replaceChildren(action('查看生成结果',() => previewMedia(result.id)));
    await loadMedia();
  }
});

let pluginVersion = 0, pluginVisit = 0;
const permissionLabel = p => p === 'kv' ? '读写此插件的本机存储' : p === 'config' ? '读取此插件的设置' : `联网访问 ${p.slice(4)}`;
async function loadPlugins(output) {
  const version = ++pluginVersion;
  const {plugins} = await command('plugin_list');
  if (version !== pluginVersion || !$('pluginPanel').open) return;
  $('examplePlugin').hidden = plugins.some(p => p.id === 'demo.echo');
  $('pluginRows').replaceChildren(...plugins.map(p => pluginCard(p,output)));
  if (!plugins.length) $('pluginRows').textContent = '还没有安装插件';
}
function pluginFields(panel, tool) {
  if (tool.input_format !== 'json') {
    const input = make('textarea');
    input.placeholder = '工具输入，请勿填写密钥';
    input.setAttribute('aria-label','插件工具输入');
    input.maxLength = 16384;
    panel.append(input);
    return () => input.value;
  }
  const {properties,required = []} = tool.schema;
  const controls = Object.entries(properties).map(([name,field]) => {
    const needed = required.includes(name);
    const title = field.title || name;
    const label = make('label',title + (needed ? ' *' : '（选填）'));
    let input;
    if (field.type === 'boolean' || field.enum) {
      input = make('select');
      input.add(new Option(needed ? '请选择' : '不填写',''));
      if (field.enum) {
        for (const option of field.enum) input.add(new Option(option,option));
      } else {
        input.add(new Option('是','true'));
        input.add(new Option('否','false'));
      }
      input.required = needed;
    } else if (field.type === 'string') {
      input = make('textarea');
      input.maxLength = 8192;
    } else {
      input = make('input');
      input.type = 'number';
      input.required = needed;
      input.step = field.type === 'integer' ? '1' : 'any';
      input.min = field.minimum ?? Number.MIN_SAFE_INTEGER;
      input.max = field.maximum ?? Number.MAX_SAFE_INTEGER;
      input.placeholder = field.type === 'integer' ? '整数' : '数字';
    }
    input.autocomplete = 'off';
    label.append(input);
    if (field.description) label.append(make('small',field.description));
    panel.append(label);
    return {name,field,input,needed,title};
  });
  return () => {
    const args = Object.create(null);
    for (const {name,field,input,needed,title} of controls) {
      if (!input.reportValidity()) throw Error(`请检查「${title}」`);
      const value = input.value;
      if (value === '' && !needed) continue;
      if (field.type === 'string') {
        const length = [...value].length;
        const min = field.minLength ?? 0, max = field.maxLength ?? 4096;
        if (length < min || length > max) throw Error(`「${title}」需要 ${min} 到 ${max} 个字符`);
        args[name] = value;
      } else {
        args[name] = field.type === 'boolean' ? value === 'true' : input.valueAsNumber;
      }
    }
    return JSON.stringify(args);
  };
}
function pluginRunner(p,apply,previousTool) {
  const selector = make('select');
  for (const tool of p.tools) selector.add(new Option(tool.name,tool.name));
  if (previousTool) selector.value = previousTool;
  const label = make('label','工具');
  label.append(selector);
  const panel = make('div');
  function render() {
    const tool = p.tools[selector.selectedIndex];
    panel.replaceChildren(make('p',tool.description));
    if (tool.agent === false) panel.append(make('small','仅手动运行'));
    const read = pluginFields(panel,tool);
    const missing = (tool.permissions ?? p.permissions).filter(right => !tool.granted.includes(right));
    if (missing.length) panel.append(make('small','未授权：' + missing.map(permissionLabel).join('、')));
    const choices = tool.granted.map(permission => {
      const box = make('input');
      box.type = 'checkbox';
      box.value = permission;
      box.checked = !permission.startsWith('net:');
      const option = make('label');
      option.append(box, document.createTextNode(` 本次允许${permissionLabel(permission)}`));
      panel.append(option);
      return box;
    });
    panel.append(action(`运行 ${tool.name}`,async () => {
      const input = read();
      if (new TextEncoder().encode(input).length > 16384) throw Error('工具输入不能超过 16 KiB');
      const approved = choices.filter(box => box.checked).map(box => box.value);
      const rights = approved.map(permissionLabel).join('、') || '无';
      for (const box of choices) if (box.value.startsWith('net:')) box.checked = false;
      selector.disabled = true;
      try {
        await apply('run',{tool:tool.name,input,approved,expected_revision:p.revision},`将输入交给 ${tool.name} 并执行一次？\n本次权限：${rights}`);
      } finally { selector.disabled = false; }
    }));
  }
  selector.onchange = render;
  render();
  return group('plugin-runner',label,panel);
}
function pluginCard(p,output) {
  const reference = {id:p.id,expected_sha256:p.sha256};
  const state = {enabled:'已启用',disabled:'已停用',faulted:'故障'}[p.status];
  const title = `${p.name} · ${p.version} · ${state}`;
  const source = p.source === 'example' ? '随附示例' : p.source === 'market' ? '云端市场' : '本机导入';
  const card = group('entry plugin',make('h3',title),make('small',`${p.id} · ${source}`),make('p',p.description));
  const digest = make('details');
  digest.append(make('summary','包校验值'),make('p',`SHA-256 ${p.sha256}`));
  card.append(digest);
  if (p.last_error) card.append(make('p',p.last_error));
  async function apply(op, fields = {}, question = '') {
    if (question && !window.confirm(`${question}\n插件 ${p.id} · ${p.version}\nSHA-256 ${p.sha256}`)) return;
    const visit = pluginVisit;
    let result;
    try {
      const response = await command('plugin_' + op,{...reference,...fields,confirmed:question ? true : undefined});
      if (op === 'run') result = {...reference,tool:fields.tool,text:response.result};
    } finally {
      if (visit === pluginVisit) await loadPlugins(result);
    }
  }
  for (const permission of p.permissions) {
    const granted = p.granted.includes(permission), label = permissionLabel(permission);
    card.append(group('row',make('span',label),action(granted ? '撤销' : '授权',() => granted
      ? apply('revoke',{permission})
      : apply('grant',{permission},`允许${label}？授权持续到撤销、更新或卸载。${permission.startsWith('net:') ? '插件可向此域名发送数据。' : ''}`))));
  }
  if (p.tasks?.length) {
    card.append(make('h4','后台任务'));
    for (const task of p.tasks) {
      const state = {scheduled:'等待运行',running:'正在运行',completed:'已完成',cancelled:'已取消'}[task.state] ?? task.state;
      const row = group('row',make('span',`${task.id} · ${state} · 尝试 ${task.attempts}`));
      if (['scheduled','running'].includes(task.state)) row.append(action('取消',() => apply('task_cancel',{task_id:task.id})));
      card.append(row);
    }
  }
  const controls = [];
  for (const [key,value] of Object.entries(p.settings)) {
    const label = make('label',p.config.properties[key].title || key);
    const field = make('input');
    field.value = value;
    field.maxLength = 512;
    field.autocomplete = 'off';
    controls.push([key,field]);
    label.append(field);
    card.append(label);
  }
  if (controls.length) card.append(make('small','设置保存在本机，请勿输入密钥。'),action('保存设置',() => {
    const settings = Object.fromEntries(controls.map(([key,field]) => [key,field.value]));
    return apply('configure',{settings});
  }));
  const result = output?.id === p.id && output.expected_sha256 === p.sha256 ? output : null;
  if (p.status === 'enabled') card.append(pluginRunner(p,apply,result?.tool));
  if (result) card.append(make('p',`${result.tool} 运行结果\n${result.text || '（空）'}`));
  const buttons = group('row');
  if (p.status === 'disabled') buttons.append(action('启用',() => apply('enable',{},'启用插件并恢复已授予的权限？')));
  else buttons.append(action('停用',() => apply('disable')),action('重载',() => apply('reload',{},'重新加载并启用插件？')));
  buttons.append(action('卸载',() => apply('remove',{},'卸载此插件并清除授权？本机设置和数据会保留，同一 ID 重装后可重新授权读取。'),'danger'));
  card.append(buttons);
  return card;
}
on('plugins','click', () => {
  pluginVisit++;
  $('pluginRows').textContent = '正在读取…';
  $('pluginPanel').showModal();
  return loadPlugins();
});
$('pluginPanel').onclose = () => {
  pluginVisit++;
  pluginVersion++;
  $('pluginForm').reset();
  $('pluginRows').replaceChildren();
};
on('reloadPlugins','click', () => loadPlugins());
on('examplePlugin','click', async () => {
  if (!window.confirm('安装随附的回声便签？本机存储和设置读取需要另外授权。')) return;
  await command('plugin_install_example',{confirmed:true});
  await loadPlugins();
});
on('pluginForm','submit', async () => {
  const file = $('packageFile').files[0], update = $('updatePlugin').checked, visit = pluginVisit;
  if (!file?.size || file.size > 512 * 1024) throw Error('请选择不超过 512 KiB 的插件 JSON 包');
  let pkg;
  try { pkg = JSON.parse(await file.text()); } catch { throw Error('无法读取插件 JSON 包'); }
  if (visit !== pluginVisit) return;
  if (typeof pkg?.manifest !== 'string' || new TextEncoder().encode(pkg.manifest).length > 16384 ||
      typeof pkg.wasm_base64 !== 'string' || !pkg.wasm_base64.length || pkg.wasm_base64.length > 349528 ||
      !Number.isSafeInteger(pkg.size) || typeof pkg.sha256 !== 'string' || !/^[a-f0-9]{64}$/.test(pkg.sha256)) throw Error('插件清单、模块长度或校验值格式有误');
  const {manifest,size,sha256} = pkg;
  const question = update ? '更新同 ID 插件并撤销旧授权？' : '安装此本地插件？安装后需单独授权。';
  if (!window.confirm(`${question}\n仅安装可信来源的包。\nSHA-256 ${sha256}\n\n${manifest}`)) return;
  await upload(pkg.wasm_base64,'plugin_import',{manifest,size,sha256,update,confirmed:true},() => visit === pluginVisit);
  if (visit === pluginVisit) {
    $('pluginForm').reset();
    await loadPlugins();
  }
});

start().catch(e => notice(e.message));

{
  let config, revision, generation = 0;
  function clearImport() {
    generation++;
    config = undefined;
    $('aiFile').value = $('aiResult').textContent = '';
    $('aiDetails').hidden = true;
    $('aiModels').replaceChildren();
  }
  $('config').addEventListener('close', clearImport);
  $('aiCancel').onclick = clearImport;
  $('aiChoose').onclick = () => { clearImport(); $('aiFile').click(); };
  on('aiFile','change',async () => {
    const file = $('aiFile').files[0], visit = generation;
    if (!file) return;
    if (file.size > 96 * 1024) throw Error('配置文件不能超过 96 KiB');
    let input;
    try { input = JSON.parse(await file.text()); } catch { throw Error('请选择有效的 AI 配置文件'); }
    const info = await command('ai_preview',{config:input});
    if (visit !== generation) return;
    config = input;
    revision = info.revision;
    $('aiOrigin').textContent = info.name + ' · ' + info.base_url + ' · ' + info.models.length + ' 个模型' + (revision ? '，将更新此连接密钥' : '');
    $('aiModels').replaceChildren(...info.models.map(m => new Option((info.tts.includes(m) ? '语音 · ' : '') + m,m,true,true)));
    $('aiDetails').hidden = false;
  });
  on('aiApply','click', async () => {
    const models = [...$('aiModels').selectedOptions].map(row => row.value);
    if (!models.length || !config) throw Error('请至少选择一个模型');
    const tts = (config.tts || []).filter(m => models.includes(m));
    const result = await command('ai_import',{config:{...config,models,tts},revision,confirmed:true});
    clearImport();
    await refresh();
    if (!$('config').open) return;
    if (tts.length && tts.length === models.length) $('purpose').value = 'tts';
    configure(result.id);
    $('aiResult').textContent = '已添加 ' + result.added + ' 个模型，跳过 ' + (models.length-result.added) + ' 个已有模型。请选择用途并绑定。';
  });
}
