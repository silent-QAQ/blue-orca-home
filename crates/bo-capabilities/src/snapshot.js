(() => {
  const body = document.querySelector('#postlist, [role="main"], main') || document.body;
  const text = body.innerText.replace(/[ \t]+/g, ' ').replace(/\n+/g, '\n').trim();
  const links = new Map();
  const platform = host => ['bilibili.com','qzone.qq.com','xiaoheihe.cn'].find(d => host === d || host.endsWith('.'+d));
  const site = platform(location.hostname.replace(/\.$/,''));
  if (site === 'qzone.qq.com') {
    const login = document.querySelector('iframe#login_frame');
    if (login?.getClientRects().length && (!login.checkVisibility ||
        login.checkVisibility({visibilityProperty:true,opacityProperty:true}))) {
      return {url:location.href, title:document.title.slice(0,200), login_required:true,
        text:'QQ 空间显示登录框，未读取动态或评论。', reading_scope:'请停止浏览，不依据登录页起草评论。',
        links:[], viewer_comments:[], evidence_text:'', truncated:false};
    }
  }
  if (site === 'xiaoheihe.cn') {
    const frame = document.querySelector('iframe#tcaptcha_iframe_dy');
    if (frame?.getClientRects().length && (!frame.checkVisibility ||
        frame.checkVisibility({visibilityProperty:true,opacityProperty:true}))) {
      return {url:location.href, title:document.title.slice(0,200), verification_required:true,
        text:'小黑盒要求安全验证，未读取帖子或评论。', reading_scope:'停止本轮访问，不依据列表标题起草评论。',
        links:[], viewer_comments:[], evidence_text:'', truncated:false};
    }
  }
  function kind(a) {
    if (!site || platform(a.hostname) !== site) return '';
    if (site === 'bilibili.com' && /^\/video\/(BV[\da-zA-Z]+|av\d+)\/?$/.test(a.pathname)) return 'bili_comment';
    if (site === 'qzone.qq.com' && /^\/\d+\/(mood|blog)\/[^/]+\/?$/.test(a.pathname)) return 'qzone_reply';
    if (site === 'xiaoheihe.cn' && /^\/(app\/)?bbs\/link\/\d+\/?$/.test(a.pathname)) return 'heybox_comment';
    return '';
  }
  // Prefer rendered detail fields over navigation, player controls and recommendations.
  // Only traverse open component trees. Comments are opinions, not source evidence.
  function videoDetail() {
    const visible = node => node?.getClientRects().length &&
      (!node.checkVisibility || node.checkVisibility({visibilityProperty:true,opacityProperty:true}));
    const clean = node => visible(node) ? (node.innerText || '').replace(/\s+/g,' ').trim() : '';
    const first = selector => {
      for (const node of document.querySelectorAll(selector)) {
        const value = clean(node);
        if (value) return value;
      }
      return '';
    };
    const title = first('h1.video-title, .video-info-title h1, h1');
    const description = first('#v_desc .desc-info-text, #v_desc .desc-info, .video-desc-container .desc-info-text, .video-desc .desc');
    const comments = new Set();
    let scanned = 0;
    let status = '';
    function visit(root, depth) {
      if (depth > 12 || scanned >= 2000 || comments.size >= 8) return;
      const nodes = depth ? root.querySelectorAll('*') : root.querySelectorAll('bili-comments, .reply-content, .root-reply .text');
      for (const node of nodes) {
        if (++scanned > 2000 || comments.size >= 8) break;
        if (node.shadowRoot) {
          visit(node.shadowRoot, depth + 1);
        } else if (node.matches('.reply-content, .root-reply .text') ||
            (root.host?.localName === 'bili-rich-text' && node.id === 'contents')) {
          const value = clean(node);
          if (value) comments.add(value.slice(0,240));
        } else if (depth && !node.childElementCount && node.matches('[role="alert"], .error, .empty, .login-tip, #empty, #error')) {
          const message = clean(node);
          if (/登录后(?:查看|浏览)评论|请先登录后查看评论/.test(message)) status = '评论区提示登录后查看评论';
          else if (!status && /评论加载失败|加载失败，请重试/.test(message)) status = '评论区提示加载失败';
        }
      }
    }
    visit(document, 0);
    // Never promote the whole page (including recommendations and comments)
    // to citation text just because the description has not rendered yet.
    const sections = [];
    if (title) sections.push('【视频标题】' + title.slice(0,200));
    if (description) sections.push('【视频简介】' + description.slice(0,2400));
    return {status, source:sections.join('\n'), evidence:['-', '暂无简介'].includes(description) ? '' : description.slice(0,2400), opinions:[...comments], clipped:description.length > 2400 || title.length > 200};
  }
  const type = kind(location);
  const discourse = !site && (
    /^discourse\b/i.test(document.querySelector('meta[name="generator"]')?.content || '') ||
    Boolean(document.querySelector('#topic-title, .topic-list'))
  );
  function postDetail(qzone) {
    const comments = qzone ? '.comments-item-bd, .comment-content, .reply-content' :
      '.comment-content, .comment-text, .reply-content, .reply-text';
    const excluded = `${comments}, .comments-list, .comment-list, .recommend-list, nav, aside`;
    const fields = qzone ? ['#blogDetailDiv', '.blog-content', '.f-info', '.feed-content'] :
      ['.link-content', '.article-content', '.post-content', '.rich-text', 'article'];
    const visible = el => el.getClientRects().length &&
      (!el.checkVisibility || el.checkVisibility({visibilityProperty:true,opacityProperty:true}));
    const clean = el => (el.innerText || '').replace(/[ \t]+/g,' ').replace(/\n+/g,'\n').trim();
    let source = '';
    for (const selector of fields) {
      const candidates = [];
      for (const node of document.querySelectorAll(selector)) {
        if (!visible(node) || node.closest(excluded) || node.querySelector(excluded)) continue;
        const value = clean(node);
        if (value) candidates.push(value);
        if (candidates.length > 1) break;
      }
      if (candidates.length === 1) { source = candidates[0]; break; }
      if (candidates.length > 1) break;
    }
    const opinions = new Set();
    let scanned = 0;
    for (const node of document.querySelectorAll(comments)) {
      if (++scanned > 250 || opinions.size >= 8) break;
      if (!visible(node) || node.closest('aside, nav, .recommend-list') || node.querySelector(comments)) continue;
      const value = clean(node);
      if (value) opinions.add(value.slice(0,240));
    }
    return {source:source.slice(0,4000), opinions:[...opinions], clipped:source.length > 4000};
  }
  const detail = type === 'bili_comment' ? videoDetail() :
    type === 'qzone_reply' || type === 'heybox_comment' ? postDetail(type === 'qzone_reply') : null;
  const content = new Map();
  let scanned = 0;
  for (const a of body.querySelectorAll('a[href]')) {
    if (++scanned > 1000 || content.size >= 20) break;
    if (a.protocol !== 'https:' || a.href.length > 512 || !a.getClientRects().length) continue;
    const label = (a.innerText || a.title || a.querySelector('img')?.alt || '').trim();
    if (!label || a.href === location.href || a.hash && a.pathname === location.pathname) continue;
    const type = kind(a);
    const video = type === 'bili_comment';
    const url = a.href;
    const bucket = type ? content : links;
    const key = type ? a.pathname.replace(/\/$/,'') : url;
    if (bucket.size < 20 && !bucket.has(key)) bucket.set(key, {url, title:label.slice(0,100), video, kind:type});
  }
  const result = {url:location.href, title:document.title.slice(0,200), text:text.slice(0,5000),
    truncated:text.length > 5000, links:[...content.values(),...links.values()].slice(0,20)};
  if (site && !detail) {
    result.evidence_text = '';
    result.reading_scope = '社区列表仅供浏览，请打开具体详情页核实来源。';
  }
  if (discourse && !detail) {
    result.forum_kind = 'discourse';
    // A topic may open at a later reply, with the first post outside the DOM.
    // Do not treat that reply or the topic list as the author's post.
    const first = /^\/t\//.test(location.pathname) ?
      document.querySelector('article[data-post-number="1"] .cooked, #post_1 .cooked') : null;
    const visible = first?.getClientRects().length &&
      (!first.checkVisibility || first.checkVisibility({visibilityProperty:true,opacityProperty:true}));
    const source = visible ? first.innerText.trim() : '';
    result.evidence_text = source.slice(0,4000);
    result.reading_scope = source ?
      '仅用论坛首帖正文作为引用依据，回复和推荐不计入。' :
      '未读到论坛首帖，仅供浏览；请从主题开头打开并核对正文。';
    if (source) {
      result.text = result.evidence_text;
      result.truncated = source.length > 4000;
    }
  }
  if (detail) {
    result.text = detail.source || (detail.opinions.length ? '未提取到作者正文' : '');
    result.truncated = detail.clipped;
    result.detail_kind = type;
    result.evidence_text = detail.evidence ?? detail.source;
    result.viewer_comments = detail.opinions;
    result.comment_status = detail.opinions.length ? '已提取可见评论' :
      detail.status ? detail.status :
      type === 'bili_comment' && document.querySelector('#commentapp:empty') &&
        !document.querySelector('bili-comments, #comment, .reply-list') ?
        '检测到空评论容器，评论组件尚未挂载，无法判断评论总数' :
      document.querySelector('bili-comments, #commentapp, #comment, .comment-container, .reply-list, .comments-list, .comment-list') ?
        '检测到评论区，但未提取到可见评论，无法判断评论总数' :
        '未检测到评论区，可能尚未加载，不能据此判断没有评论';
    result.reading_scope = type !== 'bili_comment' ?
      '仅提取公开可见文字。评论按页面顺序摘录，不作为作者正文或数字依据。' : '仅网页可见文字，未观看视频。评论为观众观点，按页面顺序摘录，不能作为视频事实依据。';
  }
  return result;
})()
