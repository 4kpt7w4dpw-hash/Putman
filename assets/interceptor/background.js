// Talks to PutMan on 127.0.0.1 only. PutMan decides which domains are shared.
import { PORT, TOKEN } from './config.js';

let config = { domains: [], cookies: false, requests: false };
let queue = { cookies: [], requests: [] };
let timer = null;
const open = new Map();

let ready;

const matches = host => {
  host = host.replace(/^\./, '').toLowerCase();
  return config.domains.some(d => host === d || host.endsWith('.' + d));
};

async function call(path, body) {
  const answer = await fetch(`http://127.0.0.1:${PORT}${path}`, {
    method: 'POST',
    headers: { 'X-PutMan-Token': TOKEN, 'Content-Type': 'application/json' },
    body: JSON.stringify(body ?? null),
  });
  if (!answer.ok) throw new Error(`PutMan answered ${answer.status}`);
  return answer.json();
}

const plain = c => ({ domain: c.domain, name: c.name, value: c.value, path: c.path });

async function refresh() {
  try {
    const old = JSON.stringify(config);
    config = await call('/config');
    if (JSON.stringify(config) !== old && config.cookies) {
      for (const domain of config.domains) queue.cookies.push(...(await chrome.cookies.getAll({ domain })).map(plain));
      flush();
    }
  } catch {
    // PutMan is not running or the bridge is off. The next alarm tries again.
    config = { domains: [], cookies: false, requests: false };
  }
}

ready = refresh();

function flush() {
  clearTimeout(timer);
  timer = setTimeout(async () => {
    for (const kind of ['cookies', 'requests']) {
      const waiting = queue[kind].splice(0, 200);
      if (waiting.length) await call('/' + kind, waiting).catch(() => {});
    }
    if (queue.cookies.length || queue.requests.length) flush();
  }, 300);
}

chrome.cookies.onChanged.addListener(async ({ removed, cookie, cause }) => {
  await ready;
  if (!config.cookies || !matches(cookie.domain) || (removed && cause === 'overwrite')) return;
  queue.cookies.push({ ...plain(cookie), gone: removed });
  flush();
});

const all = { urls: ['http://*/*', 'https://*/*'] };
const wanted = r => config.requests && matches(new URL(r.url).hostname) && !r.url.startsWith(`http://127.0.0.1:${PORT}/`);
const text = bytes => new TextDecoder().decode(bytes);

chrome.webRequest.onBeforeRequest.addListener(r => {
  let body = '';
  if (r.requestBody?.raw) body = r.requestBody.raw.map(p => (p.bytes ? text(p.bytes) : '')).join('');
  else if (r.requestBody?.formData) {
    body = Object.entries(r.requestBody.formData).flatMap(([k, vs]) => vs.map(v => `${encodeURIComponent(k)}=${encodeURIComponent(v)}`)).join('&');
  }
  open.set(r.requestId, { started: r.timeStamp, request_body: body });
}, all, ['requestBody']);

chrome.webRequest.onSendHeaders.addListener(r => {
  const entry = open.get(r.requestId);
  if (entry) entry.request_headers = (r.requestHeaders ?? []).map(h => [h.name, h.value ?? '']);
}, all, ['requestHeaders', 'extraHeaders']);

async function finish(r, error) {
  const entry = open.get(r.requestId);
  open.delete(r.requestId);
  // An event may wake this worker before it knows its settings.
  await ready;
  if (!entry || !wanted(r)) return;
  queue.requests.push({
    method: r.method,
    url: r.url,
    status: r.statusCode ?? null,
    elapsed_ms: Math.round(r.timeStamp - entry.started),
    request_headers: entry.request_headers ?? [],
    request_body: entry.request_body,
    response_headers: (r.responseHeaders ?? []).map(h => [h.name, h.value ?? '']),
    response_body: '',
    error,
  });
  flush();
}
chrome.webRequest.onCompleted.addListener(r => finish(r, null), all, ['responseHeaders', 'extraHeaders']);
chrome.webRequest.onErrorOccurred.addListener(r => finish(r, r.error), all);

chrome.alarms.create('refresh', { periodInMinutes: 0.5 });
chrome.alarms.onAlarm.addListener(refresh);
chrome.runtime.onStartup.addListener(refresh);
chrome.runtime.onInstalled.addListener(refresh);
