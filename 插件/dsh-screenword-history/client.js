window.__ModuleLoader__.load({
  id: 'dsh-screenword-history',
  factory(require) {
    const React = require('react');
    const h = React.createElement;

    // ---- 面板开关：侧栏按钮与覆盖层共享同一份状态 ----
    let open = false;
    const listeners = new Set();
    function setOpen(next) {
      if (open === next) return;
      open = next;
      for (const listener of listeners) listener();
    }
    function useOpen() {
      const [value, setValue] = React.useState(open);
      React.useEffect(() => {
        const sync = () => setValue(open);
        listeners.add(sync);
        sync();
        return () => { listeners.delete(sync); };
      }, []);
      return value;
    }

    // ---- 消息顺序：页面与抽屉共享，并记住上次选择 ----
    const ORDER_KEY = 'screenword-history.reversed';
    let reversed = false;
    try {
      reversed = window.localStorage.getItem(ORDER_KEY) === '1';
    } catch {
      reversed = false;
    }
    const orderListeners = new Set();
    function setReversed(next) {
      if (reversed === next) return;
      reversed = next;
      try {
        window.localStorage.setItem(ORDER_KEY, next ? '1' : '0');
      } catch {
        // 存储不可用时只影响记忆，不影响本次切换。
      }
      for (const listener of orderListeners) listener();
    }
    function useReversed() {
      const [value, setValue] = React.useState(reversed);
      React.useEffect(() => {
        const sync = () => setValue(reversed);
        orderListeners.add(sync);
        sync();
        return () => { orderListeners.delete(sync); };
      }, []);
      return value;
    }

    const color = {      base: 'var(--dsw-alias-bg-base)',
      layer1: 'var(--dsw-alias-bg-layer-1)',
      layer2: 'var(--dsw-alias-bg-layer-2)',
      border: 'var(--dsw-alias-border-l1)',
      strongBorder: 'var(--dsw-alias-border-l2)',
      text: 'var(--dsw-alias-label-primary)',
      muted: 'var(--dsw-alias-label-secondary)',
      brand: 'var(--dsw-alias-brand-primary)',
      error: 'var(--dsw-alias-state-error-primary)',
      success: 'var(--dsw-alias-state-success-primary)',
    };

    const mono = 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace';

    function formatTime(milliseconds) {
      if (!Number.isFinite(milliseconds)) return '—';
      const date = new Date(milliseconds);
      const pad = value => String(value).padStart(2, '0');
      return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
    }

    function shortDate(milliseconds) {
      if (!Number.isFinite(milliseconds)) return '未知';
      const date = new Date(milliseconds);
      const pad = value => String(value).padStart(2, '0');
      return `${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
    }

    async function readJson(url) {
      const response = await fetch(url, { cache: 'no-store', credentials: 'same-origin' });
      let payload = null;
      try { payload = await response.json(); } catch { payload = null; }
      if (!response.ok) throw new Error((payload && payload.error) || `HTTP ${response.status}`);
      return payload ?? {};
    }

    function useHistory(active) {
      const [sessions, setSessions] = React.useState([]);
      const [cwd, setCwd] = React.useState('');
      const [selected, setSelected] = React.useState('');
      const [transcript, setTranscript] = React.useState(null);
      const [error, setError] = React.useState('');
      const [loading, setLoading] = React.useState(false);
      const [nonce, setNonce] = React.useState(0);
      const refresh = React.useCallback(() => setNonce(value => value + 1), []);

      React.useEffect(() => {
        if (!active) return undefined;
        let cancelled = false;
        setLoading(true);
        setError('');
        readJson('/api/screenword-history/sessions').then(payload => {
          if (cancelled) return;
          const next = Array.isArray(payload.sessions) ? payload.sessions : [];
          setCwd(typeof payload.cwd === 'string' ? payload.cwd : '');
          setSessions(next);
          setSelected(previous => (previous && next.some(item => item.id === previous)) ? previous : (next[0] ? next[0].id : ''));
        }).catch(cause => {
          if (!cancelled) setError(String(cause && cause.message ? cause.message : cause));
        }).finally(() => {
          if (!cancelled) setLoading(false);
        });
        return () => { cancelled = true; };
      }, [active, nonce]);

      React.useEffect(() => {
        if (!active || !selected) { setTranscript(null); return undefined; }
        let cancelled = false;
        setLoading(true);
        setError('');
        readJson(`/api/screenword-history/transcript?session=${encodeURIComponent(selected)}`).then(payload => {
          if (!cancelled) setTranscript(payload);
        }).catch(cause => {
          if (!cancelled) setError(String(cause && cause.message ? cause.message : cause));
        }).finally(() => {
          if (!cancelled) setLoading(false);
        });
        return () => { cancelled = true; };
      }, [active, selected, nonce]);

      return { sessions, cwd, selected, setSelected, transcript, error, loading, refresh };
    }

    function Glyph({ size }) {
      return h('svg', {
        viewBox: '0 0 24 24', width: size, height: size, fill: 'none',
        stroke: 'currentColor', strokeWidth: 1.8, strokeLinecap: 'round', strokeLinejoin: 'round',
        'aria-hidden': true, style: { flex: '0 0 auto' },
      },
        h('path', { d: 'M5 7h9M5 12h7M5 17h5' }),
        h('circle', { cx: 16, cy: 15, r: 4 }),
        h('path', { d: 'M19 18l2.5 2.5' }),
      );
    }

    function HistoryAction(props) {
      const [hover, setHover] = React.useState(false);
      const wide = props && props.wide === true;
      return h('button', {
        type: 'button',
        title: 'ScreenWord 查词记录',
        'aria-label': 'ScreenWord 查词记录',
        onClick: () => setOpen(!open),
        onMouseEnter: () => setHover(true),
        onMouseLeave: () => setHover(false),
        style: {
          display: 'flex', alignItems: 'center', gap: 8, width: '100%',
          padding: wide ? '6px 10px' : '6px', border: 'none', borderRadius: 8,
          background: hover ? color.layer2 : 'transparent',
          color: hover ? color.text : color.muted,
          cursor: 'pointer', font: 'inherit', fontSize: 13, justifyContent: wide ? 'flex-start' : 'center',
        },
      }, h(Glyph, { size: 16 }), wide ? h('span', null, '查词记录') : null);
    }

    function PanelRowIcon(props) {
      const size = props && Number.isFinite(props.size) ? props.size : 18;
      return h(Glyph, { size });
    }

    function HistoryPage() {
      const data = useHistory(true);
      const reversedMode = useReversed();
      return h('div', {
        style: {
          display: 'flex', flexDirection: 'column', gap: 16,
          padding: '22px 26px 32px', width: '100%', maxWidth: 900, margin: '0 auto',
          minHeight: '100%', boxSizing: 'border-box', overflowY: 'auto', color: color.text,
        },
      },
        h('header', { style: { display: 'flex', flexDirection: 'column', gap: 6 } },
          h('h1', { style: { margin: 0, fontSize: 18, fontWeight: 650 } }, 'ScreenWord 查词记录'),
          h('p', { style: { margin: 0, fontSize: 12.5, lineHeight: 1.7, color: color.muted } },
            '只读查看 ScreenWord 的 DSH 会话。冷读，不占用写句柄，ScreenWord 可以照常写入。'),
          data.cwd
            ? h('p', {
              style: { margin: 0, fontSize: 11, color: color.muted, fontFamily: mono, overflowWrap: 'anywhere' },
            }, data.cwd)
            : null,
        ),
        h('div', { style: { display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' } },
          h(SessionChips, { sessions: data.sessions, selected: data.selected, onSelect: data.setSelected }),
          h('button', {
            type: 'button',
            onClick: data.refresh,
            style: {
              marginLeft: 'auto', padding: '5px 12px', borderRadius: 8, cursor: 'pointer',
              font: 'inherit', fontSize: 12, border: `1px solid ${color.border}`,
              background: 'transparent', color: color.muted,
            },
          }, '刷新'),
          h(OrderToggle, { reversed: reversedMode, onToggle: () => setReversed(!reversedMode) }),
        ),
        h('div', {
          style: {
            display: 'flex', flexDirection: 'column', gap: 10,
            borderTop: `1px solid ${color.border}`, paddingTop: 14,
          },
        }, h(HistoryView, { data, compact: false, reversed: reversedMode })),
      );
    }

    function RoleBadge({ role }) {
      const isUser = role === 'user';
      return h('span', {
        style: {
          display: 'inline-block', padding: '1px 7px', borderRadius: 999, fontSize: 11,
          letterSpacing: '0.02em', fontWeight: 600,
          color: isUser ? color.muted : color.brand,
          background: isUser ? color.layer2 : 'transparent',
          border: isUser ? `1px solid ${color.border}` : `1px solid ${color.brand}`,
        },
      }, isUser ? '用户' : '助手');
    }

    function Message({ message }) {
      const isUser = message.role === 'user';
      return h('article', {
        style: {
          display: 'flex', flexDirection: 'column', gap: 6,
          padding: '10px 12px', borderRadius: 10,
          border: `1px solid ${color.border}`,
          background: isUser ? color.layer1 : color.layer2,
          borderLeft: isUser ? `1px solid ${color.border}` : `3px solid ${color.brand}`,
        },
      },
        h('header', { style: { display: 'flex', alignItems: 'center', gap: 8, fontSize: 11, color: color.muted } },
          h(RoleBadge, { role: message.role }),
          message.time ? h('span', { style: { fontFamily: mono } }, formatTime(message.time)) : null,
        ),
        h('p', {
          style: {
            margin: 0, whiteSpace: 'pre-wrap', overflowWrap: 'anywhere',
            fontSize: 13.5, lineHeight: 1.72, color: color.text,
          },
        }, message.text),
      );
    }

    function SessionChips({ sessions, selected, onSelect }) {
      if (sessions.length === 0) return null;
      return h('div', {
        style: { display: 'flex', gap: 8, flexWrap: 'wrap' },
      }, sessions.map(item => {
        const active = item.id === selected;
        return h('button', {
          key: item.id,
          type: 'button',
          title: item.id,
          onClick: () => onSelect(item.id),
          style: {
            display: 'flex', alignItems: 'center', gap: 8,
            padding: '5px 10px', borderRadius: 8, cursor: 'pointer', font: 'inherit', fontSize: 12,
            border: `1px solid ${active ? color.brand : color.border}`,
            background: active ? color.layer2 : 'transparent',
            color: active ? color.text : color.muted,
          },
        },
          h('span', {
            style: {
              width: 6, height: 6, borderRadius: 999,
              background: item.live ? color.success : color.muted,
              opacity: item.live ? 1 : 0.5,
            },
          }),
          h('span', { style: { fontFamily: mono } }, shortDate(item.createdAt)),
        );
      }));
    }

    function formatTokens(value) {
      if (!Number.isFinite(value)) return null;
      if (value >= 1000) return `${(value / 1000).toFixed(1).replace(/\.0$/, '')}k`;
      return String(value);
    }

    function StatsLine({ stats, total }) {
      if (!stats) return null;
      const parts = [];
      const model = stats.model || stats.provider;
      if (model) parts.push(model);
      if (Number.isFinite(stats.turns)) parts.push(`${stats.turns} 轮`);
      if (Number.isFinite(total)) parts.push(`${total} 条`);
      if (Number.isFinite(stats.outputTokens) && stats.outputTokens > 0) parts.push(`输出 ${formatTokens(stats.outputTokens)} tok`);
      if (Number.isFinite(stats.cacheHitRate) && stats.cacheHitRate > 0) {
        parts.push(`缓存命中 ${Math.round(stats.cacheHitRate * 100)}%`);
      }
      if (Number.isFinite(stats.cost) && stats.cost > 0) {
        const symbol = stats.currency === 'USD' ? '$' : '¥';
        parts.push(`预估 ${symbol}${stats.cost >= 0.01 ? stats.cost.toFixed(2) : stats.cost.toFixed(4)}`);
      }
      if (Number.isFinite(stats.lastInputTokens) && Number.isFinite(stats.contextWindow) && stats.contextWindow > 0) {
        parts.push(`上下文 ${Math.round((stats.lastInputTokens / stats.contextWindow) * 100)}%`);
      }
      if (parts.length === 0) return null;
      return h('div', {
        style: {
          fontSize: 11.5, lineHeight: 1.6, color: color.muted,
          display: 'flex', flexWrap: 'wrap', gap: '2px 6px',
        },
      }, parts.map((part, index) => h('span', { key: part + index },
        index === 0 ? part : `· ${part}`)));
    }

    function OrderToggle({ reversed, onToggle }) {
      return h('button', {
        type: 'button',
        title: reversed ? '当前最新在上，点击改为最早在上' : '当前最早在上，点击改为最新在上',
        onClick: onToggle,
        style: {
          padding: '4px 9px', borderRadius: 7, cursor: 'pointer', font: 'inherit', fontSize: 12,
          border: `1px solid ${reversed ? color.brand : color.border}`,
          background: 'transparent', color: reversed ? color.text : color.muted,
        },
      }, reversed ? '倒序' : '正序');
    }

    function HistoryView({ data, compact, reversed }) {
      const all = data.transcript && Array.isArray(data.transcript.messages) ? data.transcript.messages : [];
      const messages = all.map((message, index) => ({ message, index }));
      if (reversed) messages.reverse();
      return h('div', {
        style: { display: 'flex', flexDirection: 'column', gap: 12, minHeight: 0, flex: 1 },
      },
        data.transcript ? h(StatsLine, { stats: data.transcript.stats, total: data.transcript.total }) : null,
        data.error
          ? h('div', {
            style: {
              padding: '10px 12px', borderRadius: 10, fontSize: 12.5, lineHeight: 1.6,
              border: `1px solid ${color.error}`, color: color.error,
            },
          }, data.error)
          : null,
        !data.error && !data.loading && data.sessions.length === 0
          ? h('div', { style: { color: color.muted, fontSize: 13, lineHeight: 1.8 } },
            'ScreenWord 还没有产生 DSH 会话。',
            h('br'),
            '在 ScreenWord 里连接一次本地 DSH 并查词后，这里就会出现记录。')
          : null,
        !data.error && data.loading && messages.length === 0
          ? h('div', { style: { color: color.muted, fontSize: 13 } }, '读取中…')
          : null,
        messages.map(({ message, index }) => h(Message, { key: `${data.selected}-${index}`, message })),
        compact ? null : h('div', {
          style: { fontSize: 11, color: color.muted, paddingTop: 4 },
        }, data.transcript ? `共 ${data.transcript.total} 条消息 · 只读快照` : '只读快照'),
      );
    }

    function HistoryDrawer() {
      const isOpen = useOpen();
      const reversedMode = useReversed();
      const data = useHistory(isOpen);
      const [hoverClose, setHoverClose] = React.useState(false);

      React.useEffect(() => {
        if (!isOpen) return undefined;
        const onKey = event => { if (event.key === 'Escape') setOpen(false); };
        window.addEventListener('keydown', onKey);
        return () => window.removeEventListener('keydown', onKey);
      }, [isOpen]);

      if (!isOpen) return null;

      const panel = {
        position: 'fixed', top: 44, right: 0, bottom: 0, width: 'min(520px, 94vw)',
        display: 'flex', flexDirection: 'column',
        background: color.layer1, color: color.text,
        borderLeft: `1px solid ${color.strongBorder}`,
        boxShadow: '-24px 0 56px rgba(0, 0, 0, 0.28)',
        pointerEvents: 'auto', zIndex: 60,
      };

      return h('div', { style: panel, role: 'dialog', 'aria-label': 'ScreenWord 查词记录' },
        h('header', {
          style: {
            display: 'flex', alignItems: 'flex-start', gap: 12,
            padding: '14px 16px 12px', borderBottom: `1px solid ${color.border}`,
          },
        },
          h('div', { style: { display: 'flex', flexDirection: 'column', gap: 4, flex: 1, minWidth: 0 } },
            h('div', { style: { fontSize: 15, fontWeight: 650, letterSpacing: '0.01em' } }, 'ScreenWord 查词记录'),
            h('div', {
              style: { fontSize: 11, color: color.muted, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' },
              title: data.cwd,
            }, data.cwd || '读取中…'),
          ),
          h(OrderToggle, { reversed: reversedMode, onToggle: () => setReversed(!reversedMode) }),
          h('button', {
            type: 'button',
            title: '刷新',
            onClick: data.refresh,
            style: {
              padding: '4px 9px', borderRadius: 7, cursor: 'pointer', font: 'inherit', fontSize: 12,
              border: `1px solid ${color.border}`, background: 'transparent', color: color.muted,
            },
          }, '刷新'),
          h('button', {
            type: 'button',
            title: '关闭',
            'aria-label': '关闭',
            onClick: () => setOpen(false),
            onMouseEnter: () => setHoverClose(true),
            onMouseLeave: () => setHoverClose(false),
            style: {
              width: 26, height: 26, borderRadius: 7, cursor: 'pointer', lineHeight: 1,
              border: `1px solid ${color.border}`,
              background: hoverClose ? color.layer2 : 'transparent',
              color: hoverClose ? color.text : color.muted, fontSize: 15,
            },
          }, '×'),
        ),
        data.sessions.length > 1
          ? h('div', { style: { padding: '10px 16px', borderBottom: `1px solid ${color.border}` } },
            h(SessionChips, { sessions: data.sessions, selected: data.selected, onSelect: data.setSelected }))
          : null,
        h('div', { style: { flex: 1, overflowY: 'auto', padding: '14px 16px', display: 'flex', flexDirection: 'column' } },
          h(HistoryView, { data, compact: true, reversed: reversedMode })),
        h('footer', {
          style: {
            display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12,
            padding: '9px 16px', borderTop: `1px solid ${color.border}`,
            fontSize: 11, color: color.muted,
          },
        },
          h('span', null, data.transcript ? `共 ${data.transcript.total} 条消息` : '只读快照'),
          h('span', { style: { display: 'flex', alignItems: 'center', gap: 12 } },
            h('span', null, '冷读，不占用 ScreenWord 的写入权限'),
            h('button', {
              type: 'button',
              onClick: () => setOpen(false),
              style: {
                padding: '3px 10px', borderRadius: 7, cursor: 'pointer', font: 'inherit', fontSize: 11.5,
                border: `1px solid ${color.border}`, background: 'transparent', color: color.text,
              },
            }, '关闭'),
          ),
        ),
      );
    }

    return {
      inject: ['slots'],
      apply(ctx) {
        ctx.slots.inject('sidebar.footer.action', () => ctx.slots.register({
          name: 'sidebar.footer.action',
          id: 'screenword-history.action',
          order: 10,
          label: () => '查词记录',
        }, HistoryAction));
        ctx.slots.inject('shell.overlay', () => ctx.slots.register({
          name: 'shell.overlay',
          id: 'screenword-history.drawer',
          order: 10,
        }, HistoryDrawer));
        ctx.slots.inject('main', () => ctx.slots.register({
          name: 'main',
          key: 'screenword-history',
        }, HistoryPage));
        ctx.slots.inject('sidebar.panellist', () => ctx.slots.register({
          name: 'sidebar.panellist',
          id: 'screenword-history',
          order: 30,
          label: () => '查词记录',
        }, PanelRowIcon));
      },
    };
  },
});
