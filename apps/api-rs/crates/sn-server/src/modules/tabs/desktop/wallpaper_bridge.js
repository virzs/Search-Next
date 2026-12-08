// 网页壁纸沙箱与宿主通过约定的消息通道同步环境和交互事件。
(() => {
  const channel = 'search-next-wallpaper-v1';
  const base = document.querySelector('base');
  if (base && location.pathname.endsWith('/')) {
    const entry = new URL(location.href);
    entry.pathname = entry.pathname.replace(/\/+$/, '');
    base.href = new URL(base.getAttribute('href'), entry).href;
  }
  const emit = (type, payload) => {
    if (parent !== window) parent.postMessage({channel, type, payload}, '*');
  };
  addEventListener('message', ({source, data}) => {
    // 仅接受父窗口发往本通道的环境更新，再逐个读取允许传入的属性。
    if (source !== parent || data?.channel !== channel || data.type !== 'environment') return;
    const env = data.payload;
    if (!env || typeof env !== 'object') return;
    const root = document.documentElement;
    if (typeof env.theme === 'string') root.dataset.theme = env.theme;
    if (typeof env.language === 'string') root.lang = root.dataset.language = env.language;
    root.dataset.reducedMotion = String(Boolean(env.reducedMotion));
    root.dataset.visible = String(env.visible !== false);
    window.dispatchEvent(new CustomEvent('search-next-wallpaper-environment', {detail: env}));
  });
  let lastActivity = -Infinity;
  for (const type of ['pointermove', 'pointerdown', 'touchstart', 'wheel', 'keydown']) {
    addEventListener(type, () => {
      // 连续指针和滚动事件只需通知宿主用户仍在活动，合并通知可以控制消息频率。
      if (performance.now() - lastActivity >= 500) {
        lastActivity = performance.now();
        emit('activity', {source: type});
      }
    }, {capture: true, passive: true});
  }
  addEventListener('keydown', event => {
    // 输入控件内的按键留在壁纸中，避免将编辑内容转发给宿主快捷键处理器。
    if (event.target?.closest?.('input,textarea,[contenteditable]')) return;
    const {key, code, ctrlKey, altKey, metaKey, shiftKey, repeat} = event;
    emit('keydown', {key, code, ctrlKey, altKey, metaKey, shiftKey, repeat});
  });
  addEventListener('beforeunload', () => emit('navigating'));
  if (document.readyState === 'loading') addEventListener('DOMContentLoaded', () => emit('ready'), {once: true});
  else emit('ready');
})();
