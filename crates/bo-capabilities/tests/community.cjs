const assert = require('node:assert/strict');
const vm = require('node:vm');
const script = require('node:fs').readFileSync(require.resolve('../src/snapshot.js'), 'utf8');
const prepareVideo = require('node:fs').readFileSync(require.resolve('../src/prepare_video.js'), 'utf8');
{
  let top = 1800, mounted = false, hydrated = false;
  const scrolls = [];
  const area = {
    getBoundingClientRect: () => ({top}),
    querySelector: selector => selector === 'bili-comments' && hydrated
      ? {shadowRoot:{querySelector: name => name === 'bili-comment-thread-renderer' ? {} : null}}
      : null,
  };
  const run = url => vm.runInNewContext(prepareVideo, {
    location: new URL(url), innerHeight: 800,
    document: {querySelector: selector => mounted && selector === '#commentapp' ? area : null},
    window: {scrollBy: (_, delta) => {scrolls.push(delta); top -= delta;}},
  });
  const video = 'https://m.bilibili.com/video/BV1234567890/';
  assert.equal(run(video), false);
  mounted = true;
  assert.equal(run(video), false);
  assert.deepEqual(scrolls, [1600]);
  hydrated = true;
  assert.equal(run(video), true);
  assert.equal(run('https://www.bilibili.com/'), true);
  assert.equal(run('https://www.bilibili.com.example.org/video/BV1234567890'), true);
  assert.deepEqual(scrolls, [1600]);
}
for (const [host,path,kind] of [
  ['www.bilibili.com','/video/BV1234567890','bili_comment'],
  ['user.qzone.qq.com','/123/mood/abc','qzone_reply'],
  ['www.xiaoheihe.cn','/app/bbs/link/123','heybox_comment'],
]) {
  const location = new URL(`https://${host}/`);
  const link = href => Object.assign(new URL(href,location),{innerText:'标题',getClientRects:()=>[1]});
  const anchors = Array.from({length:220},(_,i)=>link(`/nav/${i}`));
  anchors.push(link(`https://${host}.example.org${path}`),link(path+'?share=1'),link(path+'?share=2'));
  const document = {title:'页面',querySelector:()=>null,body:{innerText:'正文',querySelectorAll:()=>anchors}};
  const {links,evidence_text} = vm.runInNewContext(script,{document,location});
  assert.equal(evidence_text,'');
  assert.equal(vm.runInNewContext(script,{document,location:new URL('https://example.org/')}).evidence_text,undefined);
  assert.equal(links.length,20);
  assert.equal(links[0].kind,kind);
  assert.equal(links[0].url,location.origin+path+'?share=1');
  assert.equal(links.filter(l=>l.kind).length,1);
}

{
  const location = new URL('https://www.bilibili.com/video/BV1234567890/');
  const leaf = (innerText, visible=true) => ({innerText, getClientRects:()=>visible?[1]:[], matches:()=>true});
  const rich = {shadowRoot:{host:{localName:'bili-rich-text'},querySelectorAll:()=>[
    {...leaf('观众猜测增长了90%'),id:'contents',matches:()=>false}]}};
  const thread = {shadowRoot:{querySelectorAll:()=>[rich]}};
  const document = {title:'标题',querySelector:()=>null,body:{innerText:'导航'.repeat(3000),querySelectorAll:()=>[]},
    querySelectorAll:selector=>selector.startsWith('h1')?[leaf('视频标题')]:selector.startsWith('#v_desc')?
      [leaf('隐藏简介',false),leaf('介绍  30% 的变化')]:[thread,leaf('普通评论'),leaf('普通评论'),leaf('隐藏评论',false)]};
  const detail = vm.runInNewContext(script,{document,location});
  assert.match(detail.text,/介绍 30% 的变化/);
  assert.doesNotMatch(detail.text,/90%|隐藏|导航/);
  assert.deepEqual([...detail.viewer_comments],['观众猜测增长了90%','普通评论']);
  assert.match(detail.reading_scope,/未观看视频/);
  document.querySelectorAll = selector => selector.startsWith('h1')?[leaf('视频标题')]:[];
  const fallback = vm.runInNewContext(script,{document,location});
  assert.equal(fallback.text,'【视频标题】视频标题');
  assert.equal(fallback.truncated,false);
  assert.equal(fallback.evidence_text,'');
  assert.equal(detail.evidence_text,'介绍 30% 的变化');
  assert.match(detail.comment_status,/已提取可见评论/);
  assert.match(fallback.comment_status,/未检测到评论区/);
  document.querySelector = selector => selector === '#commentapp:empty' ? {} : null;
  assert.match(vm.runInNewContext(script,{document,location}).comment_status,/空评论容器/);
  document.querySelector = selector => selector.startsWith('bili-comments') ? {} : null;
  const empty = vm.runInNewContext(script,{document,location});
  assert.match(empty.comment_status,/未提取到可见评论/);
  assert.equal(empty.viewer_comments.length,0);
  const wrapper = {shadowRoot:{querySelectorAll:selector=>selector==='*'?[rich]:[]}};
  const tree = {shadowRoot:{querySelectorAll:()=>[wrapper]}};
  document.querySelectorAll = selector=>selector.startsWith('bili-comments')?[tree]:[];
  assert.deepEqual([...vm.runInNewContext(script,{document,location}).viewer_comments],['观众猜测增长了90%']);
  for (const [message,expected] of [['登录后查看评论',/登录后查看/],['评论加载失败',/加载失败/]]) {
    tree.shadowRoot.querySelectorAll=()=>[{...leaf(message),matches:s=>s.includes('alert')}];
    const limited=vm.runInNewContext(script,{document,location});
    assert.match(limited.comment_status,expected);
    assert.equal(limited.viewer_comments.length,0);
    assert.equal(limited.evidence_text,'');
  }
  document.querySelector = () => null;
  document.body.innerText = '推荐视频 450 元，评论称增长 90%';
  document.querySelectorAll = () => [];
  const missing = vm.runInNewContext(script,{document,location});
  assert.equal(missing.text,''); // rejected by browser::checked
  document.querySelectorAll = selector => selector.startsWith('bili-comments') ? [thread] : [];
  const commentsOnly = vm.runInNewContext(script,{document,location});
  assert.doesNotMatch(commentsOnly.text,/450|90%/);
  assert.equal(commentsOnly.evidence_text,'');
  assert.deepEqual([...commentsOnly.viewer_comments],['观众猜测增长了90%']);
  location.pathname = '/';
  assert.equal(vm.runInNewContext(script,{document,location}).text,document.body.innerText);
}

for (const [url, field] of [
  ['https://user.qzone.qq.com/123/mood/abc','.f-info'],
  ['https://user.qzone.qq.com/123/blog/456','#blogDetailDiv'],
  ['https://www.xiaoheihe.cn/app/bbs/link/234','.link-content'],
]) {
  const location = new URL(url);
  const postFixture = (innerText,visible=true) => ({innerText, getClientRects:()=>visible?[1]:[],
    closest:()=>null, querySelector:()=>null});
  const document = {title:'详情',body:{innerText:'推荐区 99%',querySelectorAll:()=>[]},querySelector:()=>null,
    querySelectorAll:selector=>selector===field ? candidates : selector.includes('.comment-content') ? replies : []};
  const read = () => vm.runInNewContext(script,{document,location});
  let candidates = [postFixture('未显示 86%',false),postFixture('作者正文 15%')];
  const replies = [postFixture('评论 50%'),postFixture('评论 50%'),postFixture('隐藏',false)];
  const post = read();
  assert.equal(post.text,'作者正文 15%');
  assert.equal(post.evidence_text,'作者正文 15%');
  assert.deepEqual([...post.viewer_comments],['评论 50%']);
  candidates.push(postFixture('另一个帖子 92%'));
  assert.equal(read().text,'未提取到作者正文');
  candidates = [{...postFixture('混合评论 50%'),querySelector:()=>({})}];
  assert.equal(read().text,'未提取到作者正文');
  replies.length=0;
  assert.equal(read().text,'');
}

{
  const location = new URL('https://user.qzone.qq.com/123/mood/abc');
  const frame = {getClientRects:()=>[1],checkVisibility:()=>true};
  const post = {innerText:'公开正文',getClientRects:()=>[1],closest:()=>null,querySelector:()=>null};
  const document = {title:'空间',body:{innerText:'登录',querySelectorAll:()=>[]},
    querySelector:s=>s==='iframe#login_frame'?frame:null,querySelectorAll:s=>s==='.f-info'?[post]:[]};
  const read=()=>vm.runInNewContext(script,{document,location});
  const blocked=read();
  assert.equal(blocked.login_required,true);
  assert.equal(blocked.evidence_text,'');
  assert.equal(blocked.links.length,0);
  assert.equal(blocked.viewer_comments.length,0);
  frame.checkVisibility=()=>false;
  assert.equal(read().evidence_text,'公开正文');
  frame.getClientRects=()=>[];
  assert.equal(read().evidence_text,'公开正文');
}

{
  const location = new URL('https://www.xiaoheihe.cn/app/bbs/link/456');
  const frame = {getClientRects:()=>[1],checkVisibility:()=>true};
  const post = {innerText:'作者正文',getClientRects:()=>[1],closest:()=>null,querySelector:()=>null};
  const document = {title:'帖子',body:{innerText:'导航',querySelectorAll:()=>[]},
    querySelector:s=>s==='iframe#tcaptcha_iframe_dy'?frame:null,querySelectorAll:s=>s==='.link-content'?[post]:[]};
  const read=()=>vm.runInNewContext(script,{document,location});
  const blocked=read();
  assert.equal(blocked.verification_required,true);
  assert.equal(blocked.evidence_text,'');
  assert.equal(blocked.links.length,0);
  assert.equal(blocked.viewer_comments.length,0);
  frame.checkVisibility=()=>false;
  assert.equal(read().evidence_text,'作者正文');
}
