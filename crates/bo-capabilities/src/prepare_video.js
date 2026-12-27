(() => {
  if (!['www.bilibili.com', 'm.bilibili.com', 'bilibili.com'].includes(location.hostname) ||
      !/^\/video\/(BV[\da-zA-Z]+|av\d+)\/?$/.test(location.pathname)) return true;
  const area = document.querySelector('#commentapp');
  if (!area) return false;
  const top = area.getBoundingClientRect().top;
  if (top < 0 || top > innerHeight * 0.6) window.scrollBy(0, top - innerHeight * 0.25);
  return !!area.querySelector('bili-comments')?.shadowRoot?.querySelector('bili-comment-thread-renderer');
})()
