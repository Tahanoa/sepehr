import { OrganizationMembership } from '../../../types/auth';
import { chats, contacts, selfContact, sendMessage, markRead } from '../../../services/academic-store';
import { authService } from '../../../services/auth-service';
import {
  apiClient,
  BackendChannelDto,
  BackendMessageDto,
  WsEventEnvelope,
} from '../../../services/api-client';
import { el, heading, field, input, button, status } from '../../../components/workspace';

const SEEDED_ORG_CHANNEL: Record<string, BackendChannelDto> = {
  'a0000000-0000-0000-0000-000000000101': {
    id: 'c0000000-0000-0000-0000-000000000101',
    organization_id: 'a0000000-0000-0000-0000-000000000101',
    class_id: null,
    name: 'کانال عمومی دبیرستان سپهر',
    visibility: 'org_public',
    last_seq: 1,
  },
};

function loadKnownChannels(orgId: string): BackendChannelDto[] {
  const list: BackendChannelDto[] = [];
  if (SEEDED_ORG_CHANNEL[orgId]) {
    list.push(SEEDED_ORG_CHANNEL[orgId]!);
  }
  try {
    const raw = localStorage.getItem(`polaris_backend_channels_${orgId}`);
    if (raw) {
      const parsed = JSON.parse(raw) as BackendChannelDto[];
      for (const ch of parsed) {
        if (!list.some((existing) => existing.id === ch.id)) {
          list.push(ch);
        }
      }
    }
  } catch {
    // Ignore storage error
  }
  return list;
}

function saveKnownChannel(orgId: string, ch: BackendChannelDto): void {
  const list = loadKnownChannels(orgId);
  if (!list.some((existing) => existing.id === ch.id)) {
    list.push(ch);
    try {
      localStorage.setItem(`polaris_backend_channels_${orgId}`, JSON.stringify(list));
    } catch {
      // Ignore storage error
    }
  }
}

export function createMessengerPage(m: OrganizationMembership): HTMLElement {
  if (!authService.isDemoSession()) {
    return createBackendMessengerPage(m);
  }

  const root = el('div', { className: 'workspace-page messenger-page' }),
    notice = status(),
    drafts = new Map<string, string>();
  let selected = '',
    query = '',
    mobileOpen = false;
  function render() {
    root.replaceChildren(heading('پیام‌رسان', 'گفتگوهای مرکز، در یک فضای ساده و متمرکز.'));
    try {
      const self = selfContact(m),
        people = contacts(m),
        threads = chats(m),
        grid = el('div', { className: `inbox-shell ${mobileOpen ? 'inbox-open' : ''}` }),
        side = el('aside', {
          className: 'inbox-sidebar',
          attributes: { 'aria-label': 'مخاطبان و گفتگوها' },
        }),
        content = el('section', { className: 'inbox-content' });
      const search = input(query, 'search');
      search.placeholder = 'جستجوی مخاطب…';
      side.append(field('جستجوی مخاطب', search));
      const list = el('div', { className: 'inbox-contacts' });
      function drawList() {
        list.replaceChildren();
        const filtered = people
          .filter((p) => p.name.includes(query))
          .sort((a, b) => {
            const last = (id: string) =>
              threads.find((t) => t.participants.some((p) => p.id === id))?.messages.at(-1)?.at || '';
            return last(b.id).localeCompare(last(a.id));
          });
        for (const person of filtered) {
          const thread = threads.find((t) => t.participants.some((p) => p.id === person.id)),
            last = thread?.messages.at(-1),
            unread =
              thread?.messages.filter(
                (v) => v.sender !== self.id && v.at > (thread.read[self.id] || ''),
              ).length || 0;
          const b = button('', () => {
            selected = person.id;
            mobileOpen = true;
            render();
          });
          b.className = 'inbox-contact';
          b.setAttribute('aria-label', person.name);
          if (selected === person.id) b.setAttribute('aria-current', 'true');
          const avatar = el('span', {
              className: 'contact-avatar',
              textContent: person.name.trim().slice(0, 1),
              attributes: { 'aria-hidden': 'true' },
            }),
            copy = el('span', { className: 'contact-copy' });
          copy.append(
            el('strong', { textContent: person.name }),
            el('span', { textContent: last?.text || 'شروع گفتگو', className: 'contact-preview' }),
          );
          b.append(avatar, copy);
          if (unread)
            b.append(
              el('span', { textContent: unread.toLocaleString('fa-IR'), className: 'unread-count' }),
            );
          list.append(b);
        }
        if (!filtered.length)
          list.append(el('p', { textContent: 'مخاطبی پیدا نشد.', className: 'inbox-empty' }));
      }
      search.addEventListener('input', () => {
        query = search.value;
        drawList();
      });
      drawList();
      side.append(
        list,
        el('p', {
          textContent: 'پیام‌ها فعلاً در همین مرورگر نگهداری می‌شوند.',
          className: 'inbox-local-note',
        }),
      );
      const person = people.find((p) => p.id === selected),
        thread = threads.find((t) => t.participants.some((p) => p.id === selected));
      if (person) {
        const header = el('header', { className: 'conversation-header' }),
          back = button('بازگشت به گفتگوها', () => {
            mobileOpen = false;
            render();
          });
        back.classList.add('inbox-back');
        header.append(
          back,
          el('span', { className: 'contact-avatar', textContent: person.name.trim().slice(0, 1) }),
          el('h3', { textContent: person.name, className: 'sepehr-section-title' }),
        );
        content.append(header);
        const log = el('div', {
          className: 'conversation-log',
          attributes: { role: 'log', 'aria-label': 'پیام‌های گفتگو' },
        });
        let day = '';
        for (const msg of thread?.messages || []) {
          const date = new Date(msg.at),
            nextDay = date.toLocaleDateString('fa-IR');
          if (day !== nextDay) {
            day = nextDay;
            log.append(el('p', { className: 'chat-day', textContent: day }));
          }
          const bubble = el('article', {
            className: `chat-bubble ${msg.sender === self.id ? 'chat-own' : ''}`,
          });
          bubble.append(
            el('p', { textContent: msg.text }),
            el('time', {
              textContent: date.toLocaleTimeString('fa-IR', { hour: '2-digit', minute: '2-digit' }),
              attributes: { datetime: msg.at },
            }),
          );
          log.append(bubble);
        }
        if (!thread?.messages.length)
          log.append(el('p', { textContent: 'گفتگو از اینجا شروع می‌شود.', className: 'inbox-empty' }));
        const form = el('form', { className: 'conversation-composer' }),
          text = el('textarea', {
            attributes: {
              rows: '2',
              maxlength: '4000',
              required: 'true',
              'aria-label': 'متن پیام',
              placeholder: 'پیام خود را بنویسید…',
            },
          }),
          send = el('button', {
            textContent: 'ارسال پیام',
            className: 'sepehr-primary',
            attributes: { type: 'submit' },
          });
        text.value = drafts.get(selected) || '';
        const sync = () => {
          drafts.set(selected, text.value);
          send.disabled = !text.value.trim();
        };
        text.addEventListener('input', sync);
        sync();
        form.append(text, send);
        form.addEventListener('submit', (e) => {
          e.preventDefault();
          try {
            sendMessage(m, selected, text.value);
            drafts.delete(selected);
            notice.textContent = 'پیام در این مرورگر ثبت شد.';
            render();
            root.querySelector<HTMLTextAreaElement>('[aria-label="متن پیام"]')?.focus();
          } catch (err) {
            notice.textContent = (err as Error).message;
          }
        });
        content.append(log, form, notice);
        if (thread) markRead(m, thread.id);
        queueMicrotask(() => {
          log.scrollTop = log.scrollHeight;
        });
      } else {
        content.append(
          el('div', {
            className: 'inbox-empty-state',
            innerHTML:
              '<span class="empty-orbit" aria-hidden="true">✉</span><h3>فضایی برای گفتگو</h3><p>یک مخاطب انتخاب کنید و گفتگو را ادامه دهید.</p>',
          }),
        );
      }
      grid.append(side, content);
      root.append(grid);
    } catch (e) {
      notice.textContent = (e as Error).message;
      root.append(notice);
    }
  }
  render();
  return root;
}

function createBackendMessengerPage(m: OrganizationMembership): HTMLElement {
  const root = el('div', { className: 'workspace-page messenger-page' });
  const notice = status();
  const orgId = m.organizationId;
  let channels = loadKnownChannels(orgId);
  let selectedChannelId = channels[0]?.id || '';
  let messages: BackendMessageDto[] = [];
  let mobileOpen = false;
  let loading = false;
  let wsStatus: 'connecting' | 'connected' | 'disconnected' = 'disconnected';
  let typingActive = false;

  let activeSocket: WebSocket | null = null;
  let reconnectTimer: number | null = null;
  let typingTimer: number | null = null;
  let lastTypingSentAt = 0;
  let reconnectAttempts = 0;
  let fetchAbort: AbortController | null = null;
  let disposed = false;

  const currentUserId = authService.getCurrentUser()?.id || '';

  function closeSocket() {
    if (reconnectTimer !== null) {
      window.clearTimeout(reconnectTimer);
      reconnectTimer = null;
    }
    if (typingTimer !== null) {
      window.clearTimeout(typingTimer);
      typingTimer = null;
    }
    typingActive = false;
    if (activeSocket) {
      const sock = activeSocket;
      activeSocket = null;
      sock.onopen = null;
      sock.onmessage = null;
      sock.onerror = null;
      sock.onclose = null;
      if (sock.readyState === WebSocket.OPEN || sock.readyState === WebSocket.CONNECTING) {
        sock.close(1000, 'CHANNEL_SWITCH_OR_UNMOUNT');
      }
    }
    wsStatus = 'disconnected';
  }

  function mergeMessages(incoming: BackendMessageDto[]) {
    if (incoming.length === 0) return;
    const byId = new Map(messages.map((msg) => [msg.id, msg]));
    for (const msg of incoming) {
      byId.set(msg.id, msg);
    }
    messages = Array.from(byId.values()).sort((a, b) => a.seq - b.seq);
  }

  function handleWsEvent(channelId: string, env: WsEventEnvelope) {
    if (env.channel_id !== channelId) return;

    if (env.type === 'message.created') {
      const p = env.payload;
      const msgId = String(p.message_id || '');
      if (!msgId) return;
      const dto: BackendMessageDto = {
        id: msgId,
        channel_id: env.channel_id,
        seq: env.seq,
        sender_id: String(p.sender_id || ''),
        body: String(p.body || ''),
        attachment_asset_id: p.attachment_asset_id ? String(p.attachment_asset_id) : null,
        version: Number(p.version || 1),
        deleted: false,
        created_at: env.occurred_at || new Date().toISOString(),
        edited_at: null,
      };
      mergeMessages([dto]);
      typingActive = false;
      void apiClient.updateReadReceipt(channelId, dto.seq).catch(() => undefined);
      render();
      return;
    }

    if (env.type === 'message.updated') {
      const msgId = String(env.payload.message_id || '');
      const idx = messages.findIndex((msg) => msg.id === msgId);
      if (idx >= 0) {
        const existing = messages[idx]!;
        messages[idx] = {
          ...existing,
          body: String(env.payload.body ?? existing.body),
          version: Number(env.payload.version ?? existing.version + 1),
          edited_at: env.occurred_at || new Date().toISOString(),
        };
        render();
      }
      return;
    }

    if (env.type === 'message.deleted') {
      const msgId = String(env.payload.message_id || '');
      const idx = messages.findIndex((msg) => msg.id === msgId);
      if (idx >= 0) {
        const existing = messages[idx]!;
        messages[idx] = {
          ...existing,
          body: '[deleted]',
          deleted: true,
        };
        render();
      }
      return;
    }

    if (env.type === 'presence.typing') {
      const typerId = String(env.payload.user_id || '');
      if (typerId && typerId !== currentUserId) {
        typingActive = true;
        if (typingTimer !== null) window.clearTimeout(typingTimer);
        const ttl = Math.min(5000, Math.max(1500, Number(env.payload.ttl_ms || 4000)));
        typingTimer = window.setTimeout(() => {
          typingActive = false;
          render();
        }, ttl);
        render();
      }
    }
  }

  async function resyncGap(channelId: string) {
    const lastSeq = messages.at(-1)?.seq;
    try {
      const missed = await apiClient.listMessages(
        channelId,
        lastSeq ? { after_seq: lastSeq } : undefined,
      );
      if (missed.length > 0 && selectedChannelId === channelId) {
        mergeMessages(missed);
        const newestSeq = messages.at(-1)?.seq;
        if (newestSeq) {
          void apiClient.updateReadReceipt(channelId, newestSeq).catch(() => undefined);
        }
        render();
      }
    } catch {
      // Ignore resync error if disconnected
    }
  }

  function connectWebSocket(channelId: string) {
    closeSocket();
    if (disposed || !channelId) return;

    const sock = apiClient.openChannelWebSocket(channelId);
    if (!sock) return;

    activeSocket = sock;
    wsStatus = 'connecting';

    sock.onopen = () => {
      if (activeSocket !== sock || disposed) return;
      wsStatus = 'connected';
      if (reconnectAttempts > 0) {
        void resyncGap(channelId);
      }
      reconnectAttempts = 0;
      render();
    };

    sock.onmessage = (event) => {
      if (activeSocket !== sock || disposed) return;
      try {
        const envelope = JSON.parse(String(event.data)) as WsEventEnvelope;
        handleWsEvent(channelId, envelope);
      } catch {
        // Ignore malformed frame
      }
    };

    sock.onerror = () => {
      // onclose handles reconnect
    };

    sock.onclose = (ev) => {
      if (activeSocket !== sock) return;
      activeSocket = null;
      wsStatus = 'disconnected';
      if (disposed || selectedChannelId !== channelId || !root.isConnected) return;
      if (ev.code === 4001) {
        notice.textContent = 'اتصال زنده به دلیل ابطال نشست بسته شد.';
        render();
        return;
      }
      const delayMs = Math.min(15000, 1000 * Math.pow(2, reconnectAttempts));
      reconnectAttempts += 1;
      reconnectTimer = window.setTimeout(() => {
        if (!disposed && selectedChannelId === channelId && root.isConnected) {
          connectWebSocket(channelId);
        }
      }, delayMs);
    };
  }

  async function fetchMessages(channelId: string) {
    if (!channelId) return;
    fetchAbort?.abort();
    fetchAbort = new AbortController();
    loading = true;
    messages = [];
    render();
    try {
      const list = await apiClient.listMessages(channelId, undefined, fetchAbort.signal);
      if (selectedChannelId !== channelId || disposed) return;
      messages = [...list].sort((a, b) => a.seq - b.seq);
      const lastSeq = messages.at(-1)?.seq;
      if (lastSeq) {
        void apiClient.updateReadReceipt(channelId, lastSeq).catch(() => undefined);
      }
      notice.textContent = '';
      connectWebSocket(channelId);
    } catch (err) {
      if (err instanceof DOMException && err.name === 'AbortError') return;
      notice.textContent = (err as Error).message || 'خطا در دریافت پیام‌ها از سرور.';
    } finally {
      loading = false;
      if (!disposed) render();
    }
  }

  function render() {
    root.replaceChildren(
      heading('پیام‌رسان سازمانی (متصل به دیتابیس و WebSocket)', 'کانال‌های ارتباطی ثبت‌شده در PostgreSQL با همگام‌سازی زنده.'),
    );
    const grid = el('div', { className: `inbox-shell ${mobileOpen ? 'inbox-open' : ''}` });
    const side = el('aside', {
      className: 'inbox-sidebar',
      attributes: { 'aria-label': 'کانال‌های گفتگو' },
    });
    const content = el('section', { className: 'inbox-content' });

    const list = el('div', { className: 'inbox-contacts' });
    for (const ch of channels) {
      const b = button('', () => {
        selectedChannelId = ch.id;
        mobileOpen = true;
        void fetchMessages(ch.id);
      });
      b.className = 'inbox-contact';
      b.setAttribute('aria-label', ch.name);
      if (selectedChannelId === ch.id) b.setAttribute('aria-current', 'true');
      const avatar = el('span', {
        className: 'contact-avatar',
        textContent: ch.name.trim().slice(0, 1) || '#',
      });
      const copy = el('span', { className: 'contact-copy' });
      copy.append(
        el('strong', { textContent: ch.name }),
        el('span', {
          textContent: ch.visibility === 'org_public' ? 'کانال عمومی سازمان' : 'کانال اختصاصی',
          className: 'contact-preview',
        }),
      );
      b.append(avatar, copy);
      list.append(b);
    }

    if (m.role === 'school_admin' || m.role === 'institute_admin') {
      const newChanForm = el('form', { className: 'space-y-2 pt-2 border-t border-gray-200' });
      const chanInput = input('', 'text');
      chanInput.placeholder = 'نام کانال جدید (مثلاً: اطلاع‌رسانی)…';
      const chanBtn = button('ایجاد کانال جدید در سرور', async () => {
        const name = chanInput.value.trim();
        if (!name) return;
        try {
          const created = await apiClient.createChannel(orgId, { name, visibility: 'org_public' });
          saveKnownChannel(orgId, created);
          channels = loadKnownChannels(orgId);
          selectedChannelId = created.id;
          chanInput.value = '';
          notice.textContent = `کانال «${created.name}» در پایگاه داده ایجاد شد.`;
          void fetchMessages(created.id);
        } catch (err) {
          notice.textContent = (err as Error).message;
          render();
        }
      });
      chanBtn.className = 'sepehr-secondary w-full';
      newChanForm.addEventListener('submit', (e) => {
        e.preventDefault();
        chanBtn.click();
      });
      newChanForm.append(chanInput, chanBtn);
      side.append(list, newChanForm);
    } else {
      side.append(list);
    }

    const wsStatusLabel =
      wsStatus === 'connected'
        ? 'اتصال زنده (WebSocket) برقرار است'
        : wsStatus === 'connecting'
          ? 'در حال برقراری اتصال زنده…'
          : 'در انتظار اتصال زنده';

    side.append(
      el('p', {
        textContent: `${wsStatusLabel} · ذخیره مستقیم در PostgreSQL`,
        className: 'inbox-local-note',
      }),
    );

    const activeChannel = channels.find((c) => c.id === selectedChannelId);
    if (activeChannel) {
      const header = el('header', { className: 'conversation-header' });
      const back = button('بازگشت به کانال‌ها', () => {
        mobileOpen = false;
        render();
      });
      back.classList.add('inbox-back');
      header.append(
        back,
        el('span', { className: 'contact-avatar', textContent: activeChannel.name.trim().slice(0, 1) || '#' }),
        el('h3', { textContent: activeChannel.name, className: 'sepehr-section-title' }),
      );
      if (typingActive) {
        header.append(el('span', { className: 'text-xs text-emerald-700 mr-auto', textContent: 'در حال نوشتن…' }));
      }
      content.append(header);

      const log = el('div', {
        className: 'conversation-log',
        attributes: { role: 'log', 'aria-label': 'پیام‌های کانال' },
      });

      if (loading && messages.length === 0) {
        log.append(el('p', { textContent: 'در حال دریافت پیام‌ها از پایگاه داده…', className: 'inbox-empty' }));
      } else if (messages.length === 0) {
        log.append(el('p', { textContent: 'هنوز پیامی در این کانال ثبت نشده است.', className: 'inbox-empty' }));
      } else {
        for (const msg of messages) {
          const isOwn = msg.sender_id === currentUserId;
          const bubble = el('article', {
            className: `chat-bubble ${isOwn ? 'chat-own' : ''}`,
          });
          const date = new Date(msg.created_at);
          bubble.append(
            el('p', { textContent: msg.deleted ? '[حذف شده]' : msg.body }),
            el('time', {
              textContent: `#${msg.seq} · ${date.toLocaleTimeString('fa-IR', { hour: '2-digit', minute: '2-digit' })}`,
              attributes: { datetime: msg.created_at },
            }),
          );
          log.append(bubble);
        }
      }

      const form = el('form', { className: 'conversation-composer' });
      const text = el('textarea', {
        attributes: {
          rows: '2',
          maxlength: '4000',
          required: 'true',
          'aria-label': 'متن پیام',
          placeholder: 'پیام خود را بنویسید (ارسال آنی و ذخیره در دیتابیس)…',
        },
      });
      const send = el('button', {
        textContent: 'ارسال پیام',
        className: 'sepehr-primary',
        attributes: { type: 'submit' },
      });
      send.disabled = true;
      text.addEventListener('input', () => {
        send.disabled = !text.value.trim();
        const now = Date.now();
        if (
          text.value.trim() &&
          activeSocket?.readyState === WebSocket.OPEN &&
          now - lastTypingSentAt > 2500
        ) {
          lastTypingSentAt = now;
          activeSocket.send(JSON.stringify({ type: 'typing' }));
        }
      });
      form.append(text, send);
      form.addEventListener('submit', async (e) => {
        e.preventDefault();
        const bodyText = text.value.trim();
        if (!bodyText) return;
        send.disabled = true;
        try {
          const sent = await apiClient.sendMessage(activeChannel.id, bodyText);
          mergeMessages([sent]);
          text.value = '';
          notice.textContent = `پیام با شماره توالی ${sent.seq} در پایگاه داده ثبت شد.`;
          void apiClient.updateReadReceipt(activeChannel.id, sent.seq).catch(() => undefined);
          render();
          root.querySelector<HTMLTextAreaElement>('[aria-label="متن پیام"]')?.focus();
        } catch (err) {
          notice.textContent = (err as Error).message || 'خطا در ارسال پیام به سرور.';
          send.disabled = false;
        }
      });

      content.append(log, form, notice);
      queueMicrotask(() => {
        log.scrollTop = log.scrollHeight;
      });
    } else {
      content.append(
        el('div', {
          className: 'inbox-empty-state',
          innerHTML:
            '<span class="empty-orbit" aria-hidden="true">✉</span><h3>کانالی انتخاب نشده است</h3><p>یک کانال ایجاد یا انتخاب کنید.</p>',
        }),
      );
    }

    grid.append(side, content);
    root.append(grid);
  }

  // Tear down WebSocket & timers automatically when navigated away from the page
  if (typeof MutationObserver !== 'undefined' && typeof document !== 'undefined') {
    const observer = new MutationObserver(() => {
      if (!root.isConnected) {
        disposed = true;
        fetchAbort?.abort();
        closeSocket();
        observer.disconnect();
      }
    });
    queueMicrotask(() => {
      if (root.parentElement) {
        observer.observe(root.parentElement, { childList: true });
      }
    });
  }

  render();
  if (selectedChannelId) {
    void fetchMessages(selectedChannelId);
  }
  return root;
}
