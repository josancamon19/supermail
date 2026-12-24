// Stateless HTTPS receiver. Only two files are deployed. Private storage
// holds the service key and anonymous activity events with a lifecycle rule.
import { createServer } from 'node:http';
import { createHmac, randomBytes, timingSafeEqual } from 'node:crypto';
import { pathToFileURL } from 'node:url';
const bucket = process.env.BUCKET;
const id = () => randomBytes(12).toString('hex');
const same = (a, b) =>
  Buffer.byteLength(a) === Buffer.byteLength(b) && timingSafeEqual(Buffer.from(a), Buffer.from(b));
const pixel = Buffer.from('R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7', 'base64');
let bearer,
  deadline = 0,
  secret,
  shared;
async function cloud(prefix, query, body) {
  if (Date.now() > deadline) {
    const response = await fetch(
      'http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/token',
      { headers: { 'Metadata-Flavor': 'Google' }, signal: AbortSignal.timeout(2300) },
    );
    if (!response.ok) throw Error('metadata');
    const grant = await response.json();
    bearer = grant.access_token;
    deadline = Date.now() + Math.max(30, grant.expires_in - 90) * 1000;
  }
  const headers = { Authorization: 'Bearer ' + bearer };
  if (body !== undefined) headers['Content-Type'] = 'application/octet-stream';
  const res = await fetch(
    'https://storage.googleapis.com/' + prefix + '?' + new URLSearchParams(query),
    { headers, signal: AbortSignal.timeout(3600), method: body !== undefined ? 'POST' : 'GET', body },
  );
  if (!res.ok) throw Error('storage');
  return res;
}
const objectRoot = 'storage/v1/b/' + bucket + '/o';
const storage = {
  async key() {
    if (!secret)
      secret = (await (await cloud(objectRoot + '/config%2Fkey', { alt: 'media' })).text()).trim();
    if (!/^[\w-]{43}$/.test(secret)) throw Error('key');
    return secret;
  },
  async sharedKey() {
    if (!shared) {
      const key = (
        await (await cloud(objectRoot + '/config%2Fshared-v2', { alt: 'media' })).text()
      ).trim();
      if (!/^[\w-]{43}$/.test(key)) throw Error('key');
      shared = key;
    }
    return shared;
  },
  async save(name) {
    const r = await cloud(
      'upload/' + objectRoot,
      { name, uploadType: 'media', ifGenerationMatch: '0', fields: 'name' },
      '1',
    );
    await r.text();
  },
  async list(from, token, prefix) {
    const query = {
      prefix,
      startOffset: prefix + String(from).padStart(13, '0'),
      // Limit every listing to timestamps directly under this prefix.
      // In particular the original v1 feed must never include v2 subfolders.
      endOffset: prefix + ':',
      maxResults: '500',
      fields: 'items(name),nextPageToken',
    };
    if (token) query.pageToken = token;
    const r = await (await cloud(objectRoot, query)).json();
    return { names: (r.items || []).map((i) => i.name), next: r.nextPageToken || '' };
  },
};

function classify(h) {
  const ua = String(h['user-agent'] || '')
    .toLowerCase()
    .slice(0, 512);
  const purpose = String(h.purpose || h['sec-purpose'] || h['x-purpose'] || '').toLowerCase();
  const agent = /googleimageproxy/.test(ua)
    ? 'Gmail'
    : /yahoomailproxy|yahoo! slurp/.test(ua)
      ? 'Yahoo'
      : /outlook|microsoft office/.test(ua)
        ? 'Outlook'
        : /edg\//.test(ua)
          ? 'Edge'
          : /firefox|fxios/.test(ua)
            ? 'Firefox'
            : /chrome|crios/.test(ua)
              ? 'Chrome'
              : /applemail|mail\//.test(ua)
                ? 'Mail'
                : /safari/.test(ua)
                  ? 'Safari'
                  : 'Unknown';
  const automated =
    /bot|scan|security|safelinks|spider|crawler|proofpoint|barracuda|mimecast|curl|wget|headless|preview|urlinspection|python-requests|microsoftpreview|slackbot/.test(
      ua,
    ) || /prefetch|preview/.test(purpose);
  const proxy = /googleimageproxy|yahoomailproxy|proxy|appleprivatemail/.test(ua);
  const platform =
    proxy || automated
      ? 'Unknown'
      : /iphone|ipad|ipod/.test(ua)
        ? 'iOS'
        : /android/.test(ua)
          ? 'Android'
          : /windows/.test(ua)
            ? 'Windows'
            : /macintosh|mac os x/.test(ua)
              ? 'macOS'
              : /linux/.test(ua)
                ? 'Linux'
                : 'Unknown';
  return [automated ? 'automated' : proxy ? 'proxy' : 'unverified', agent, platform];
}

function event(name, prefix) {
  const [date, key, kind, source, client, platform, unique] = name.slice(prefix.length).split('.');
  return { at: Number(date), key, kind, source, client, platform, unique };
}

function destination(res, hash, sharedFeed) {
  // The URL is in a fragment. Validate it against the signed digest on the
  // recipient's device. The service cannot be used as an unsigned redirect.
  const nonce = id();
  res.setHeader('Content-Type', 'text/html; charset=utf-8');
  res.setHeader(
    'Content-Security-Policy',
    "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; connect-src 'self'; script-src 'nonce-" +
      nonce +
      "'; style-src 'nonce-" +
      nonce +
      "'",
  );
  // Anyone can request a new feed. Require an explicit visit for public
  // links, so this origin cannot become an automatic redirect to any site.
  const sharedPage = sharedFeed
    ? `<meta name="viewport" content="width=device-width, initial-scale=1">
  <style nonce="${nonce}">body{margin:0;display:grid;min-height:100svh;place-items:center;background:#f6f7fa;color:#1c2130;font:16px/1.5 -apple-system,BlinkMacSystemFont,system-ui,sans-serif}main{width:min(84vw,27rem)}p{color:#535d70}h1{font-weight:550;font-size:1.4rem}strong{display:block;overflow-wrap:anywhere;margin-bottom:1.2rem}a{background:#484ac2;border-radius:9px;padding:.72rem 1rem;display:inline-block;color:#fff;text-decoration:none}a:focus-visible{outline:3px solid #8794ff;outline-offset:3px}small{color:#616b7b;display:block;margin-top:1.4rem}</style>`
    : '';
  res.end(`<!doctype html><meta charset="utf-8"><meta name="referrer" content="no-referrer"><title>Open link</title>${sharedPage}<main><p id="note">Opening link…</p></main><noscript>JavaScript is needed to validate this link. Use the original address in the plain text email.</noscript><script nonce="${nonce}">
(async()=>{
 const caught=location.hash.slice(1).replace(/-/g,'+').replace(/_/g,'/');
 const bytes=Uint8Array.from(atob(caught),c=>c.charCodeAt(0));
 const digest=new Uint8Array(await crypto.subtle.digest('SHA-256',bytes));
 if(btoa(String.fromCharCode(...digest)).replaceAll('+','-').replaceAll('/','_').replaceAll('=','')!=='${hash}')throw Error();
 const url=new URL(new TextDecoder().decode(bytes));
 if(!['https:','http:'].includes(url.protocol)||url.username||url.password)throw Error();
 if(${!!sharedFeed}){
   const main=document.querySelector('main');
   const title=document.createElement('h1');title.textContent='Open this website?';
   const domain=document.createElement('strong');domain.textContent=url.origin;
   const link=document.createElement('a');link.href=url.href;link.rel='noreferrer noopener';link.textContent='Continue to site';
   link.addEventListener('click',()=>{try{navigator.sendBeacon(location.pathname,'')}catch{}});
   const note=document.createElement('small');note.textContent='This link was shared through Supermail. The sender may see your visit.';
   main.replaceChildren(title,domain,link,note);
   return;
 }
 const go=()=>{if(document.visibilityState==='hidden')return;document.removeEventListener('visibilitychange',go);try{navigator.sendBeacon(location.pathname,'')}catch{} location.replace(url.href)};
 document.addEventListener('visibilitychange',go);go();
})().catch(()=>{document.getElementById('note').textContent='This link is incomplete or invalid. Use the original address in the plain text email.'});
</script>`);
}

function sign(secret, data) {
  return createHmac('sha256', secret).update(data).digest('base64url');
}
function credentials(root, feed) {
  return { feed, signing: sign(root, 'sign/' + feed), reading: sign(root, 'read/' + feed) };
}

export function receiver(db = storage, desktopId = process.env.GOOGLE_DESKTOP_CLIENT_ID || '') {
  // Minute budgets are per instance. Saturated event storage must still serve links.
  const budget = new Map();
  let windowStart = Date.now();
  function allow(label, limit) {
    if (Date.now() - windowStart >= 60000) {
      budget.clear();
      windowStart = Date.now();
    }
    const n = budget.get(label) || 0;
    if (n >= limit) return false;
    if (!n && budget.size >= 14000) return false;
    budget.set(label, n + 1);
    return true;
  }
  return createServer(async (req, res) => {
    res.setHeader('Cache-Control', 'private, no-store, no-cache, max-age=0');
    res.setHeader('Referrer-Policy', 'no-referrer');
    res.setHeader('X-Content-Type-Options', 'nosniff');
    res.setHeader('X-Robots-Tag', 'noindex, nofollow');
    const reply = (code, body = '') => {
      res.statusCode = code;
      res.end(body);
    };
    try {
      const url = new URL(req.url, 'https://local.invalid'),
        path = url.pathname;
      if (path === '/health' && req.method === 'GET') return reply(200, 'ok');
      // A publisher may supply the public Desktop client ID. All OAuth
      // codes, the PKCE verifier and Google tokens stay off this service.
      if (path === '/v2/desktop' && req.method === 'GET') {
        if (!/^[0-9]+-[a-z0-9_-]+\.apps\.googleusercontent\.com$/i.test(desktopId)) return reply(404);
        res.setHeader('Content-Type', 'application/json');
        return reply(200, JSON.stringify({ client_id: desktopId }));
      }
      // The server chooses a fresh, unguessable feed. Clients cannot supply
      // an account name, email, previous ID or request another user's keys.
      if (path === '/v2/register') {
        if (req.method !== 'POST') return reply(405);
        if (
          req.headers['x-supermail'] !== '2' ||
          req.headers.origin ||
          req.headers['transfer-encoding'] ||
          Number(req.headers['content-length'] || 0) !== 0 ||
          url.search
        )
          return reply(400);
        if (!allow('register', 60)) return reply(429);
        const feed = randomBytes(24).toString('base64url');
        res.setHeader('Content-Type', 'application/json');
        return reply(201, JSON.stringify(credentials(await db.sharedKey(), feed)));
      }
      const scoped = /^\/v2\/([\w-]{32})(\/.+)$/.exec(path);
      const feed = scoped?.[1];
      const routePath = scoped?.[2] || path;
      const prefix = feed ? 'events/v2/' + feed + '/' : 'events/';
      if ((feed ? routePath === '/events' : path === '/v1/events') && req.method === 'GET') {
        const expected = feed ? credentials(await db.sharedKey(), feed).reading : await db.key();
        if (!same(req.headers.authorization || '', 'Bearer ' + expected)) return reply(401);
        const from = Number(url.searchParams.get('from') || 0);
        const token = url.searchParams.get('cursor') || '';
        if (!Number.isSafeInteger(from) || from < 0 || token.length > 1500) return reply(400);
        if (feed && (!allow('read/' + feed, 125) || !allow('read', 1200))) return reply(429);
        const now = Date.now();
        const page = await db.list(from, token, prefix);
        // Check the prefix again on each row, even with page tokens.
        const events = page.names
          .filter(
            (n) =>
              n.startsWith(prefix) &&
              /^\d{13}\.[\w-]{32}\.(image|request|follow)\.[\w-]+\.[\w-]+\.[\w-]+\.[a-f0-9]{24}$/.test(
                n.slice(prefix.length),
              ),
          )
          .map((n) => event(n, prefix));
        res.setHeader('Content-Type', 'application/json');
        return reply(200, JSON.stringify({ events, next: page.next, now }));
      }
      const match = /^\/(o|c)\/([\w-]{32})\/(?:([\w-]{43})\/)?([\w-]{43})(\.gif)?$/.exec(routePath);
      if (!match) return reply(404);
      const [, route, key, hash, signature, gif] = match;
      if ((route === 'c') !== !!hash || (route === 'o') !== !!gif) return reply(404);
      const secret = feed ? credentials(await db.sharedKey(), feed).signing : await db.key();
      const expected = sign(secret, route + '/' + key + (hash ? '/' + hash : ''));
      if (!same(signature, expected)) return reply(404);
      if (req.method === 'HEAD') return reply(204);
      if (!['GET', 'POST'].includes(req.method) || (route === 'o' && req.method !== 'GET'))
        return reply(405);
      const at = Date.now();
      const kind = route === 'o' ? 'image' : req.method === 'GET' ? 'request' : 'follow';
      if (
        allow(prefix + key + kind, 60) &&
        (!feed || (allow('write/' + feed, 300) && allow('write', 3000)))
      ) {
        const name = prefix + [at, key, kind, ...classify(req.headers), id()].join('.');
        try {
          await db.save(name);
        } catch {
          console.error('Activity write failed');
        }
      }
      if (route === 'o') {
        res.setHeader('Content-Type', 'image/gif');
        return reply(200, pixel);
      }
      if (req.method === 'POST') return reply(204);
      return destination(res, hash, !!feed);
    } catch {
      if (!res.headersSent) reply(503);
      else res.end();
    }
  });
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  receiver().listen(Number(process.env.PORT || 8080), '0.0.0.0');
