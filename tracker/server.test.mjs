import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createHmac, randomBytes, createHash } from 'node:crypto';
import { receiver } from './server.mjs';
test('signed routes, private feed, redirect isolation and no remote addresses in activity', async (t) => {
  const names = [];
  const key = randomBytes(32).toString('base64url');
  const server = receiver({
    key: async () => key,
    save: async (name) => names.push(name),
    list: async () => ({ names, next: '' }),
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => server.close());
  const base = 'http://127.0.0.1:' + server.address().port;
  const route = (p) => base + '/' + p + '/' + createHmac('sha256', key).update(p).digest('base64url');
  const tag = randomBytes(24).toString('base64url');
  const img = route('o/' + tag) + '.gif';
  const dest = 'https://example.org/page?test=yes#here';
  const link = route('c/' + tag + '/' + createHash('sha256').update(dest).digest('base64url'));
  assert.equal((await fetch(base + '/v1/events')).status, 401);
  assert.equal((await fetch(img.replace(tag, 'A'.repeat(32)))).status, 404);
  assert.equal((await fetch(img, { method: 'HEAD' })).status, 204);
  assert.equal(names.length, 0);
  const image = await fetch(img, { headers: { 'User-Agent': 'GoogleImageProxy' } });
  assert.equal(image.headers.get('content-type'), 'image/gif');
  const redirect = await fetch(link, { headers: { 'User-Agent': 'SafeLinks preview' } });
  assert.equal(redirect.status, 200);
  assert.ok(!(await redirect.text()).includes('example.org'));
  assert.equal((await fetch(link, { method: 'POST' })).status, 204);
  const events = (
    await (await fetch(base + '/v1/events', { headers: { Authorization: 'Bearer ' + key } })).json()
  ).events;
  assert.deepEqual(
    events.map((e) => e.kind),
    ['image', 'request', 'follow'],
  );
  assert.equal(events[0].source, 'proxy');
  assert.equal(events[1].source, 'automated');
  assert.ok(!JSON.stringify(events).includes('127.0.0.1'));
});

test('fresh mailbox feeds are isolated even when the storage adapter returns other rows', async (t) => {
  const names = [],
    root = randomBytes(32).toString('base64url'),
    legacy = randomBytes(32).toString('base64url');
  const server = receiver({
    key: async () => legacy,
    sharedKey: async () => root,
    save: async (n) => names.push(n),
    list: async () => ({ names, next: '' }),
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => server.close());
  const base = 'http://127.0.0.1:' + server.address().port;
  const register = (init = {}) =>
    fetch(base + '/v2/register', { method: 'POST', headers: { 'X-Supermail': '2' }, ...init });
  assert.equal((await register({ body: 'do not choose my feed' })).status, 400);
  assert.equal(
    (await register({ headers: { 'X-Supermail': '2', Origin: 'https://example.org' } })).status,
    400,
  );
  const a = await (await register()).json(),
    b = await (await register()).json();
  assert.notEqual(a.feed, b.feed);
  assert.notEqual(a.reading, a.signing);
  const read = (id, token) =>
    fetch(base + (id ? '/v2/' + id + '/events' : '/v1/events'), {
      headers: { Authorization: 'Bearer ' + token },
    });
  const tag = randomBytes(24).toString('base64url');
  const route = (feed, key, path = 'o/' + tag) =>
    base +
    '/v2/' +
    feed +
    '/' +
    path +
    '/' +
    createHmac('sha256', key).update(path).digest('base64url') +
    (path.startsWith('o/') ? '.gif' : '');
  for (const wrong of [a.signing, legacy, b.reading, root]) {
    assert.equal((await read(a.feed, wrong)).status, 401);
  }
  assert.equal((await read(null, a.reading)).status, 401);
  for (const wrong of [a.reading, legacy, b.signing, root]) {
    assert.equal((await fetch(route(a.feed, wrong))).status, 404);
  }
  assert.equal(names.length, 0);
  assert.equal((await fetch(route(a.feed, a.signing))).status, 200);
  assert.equal((await (await read(b.feed, b.reading)).json()).events.length, 0);
  const hash = createHash('sha256').update('https://example.org').digest('base64url');
  const link = route(b.feed, b.signing, 'c/' + tag + '/' + hash);
  const page = await (await fetch(link)).text();
  assert(page.includes('Continue to site'));
  assert(!page.includes(b.reading) && !page.includes(b.signing) && !page.includes('example.org'));
  assert.equal((await fetch(link, { method: 'POST' })).status, 204);
  const events = async (cred) =>
    (await (await read(cred.feed, cred.reading)).json()).events.map((e) => e.kind);
  assert.deepEqual(await events(a), ['image']);
  assert.deepEqual(await events(b), ['request', 'follow']);
  assert.equal((await (await read(null, legacy)).json()).events.length, 0);
  for (let i = 0; i < 60; i++) await fetch(route(a.feed, a.signing));
  assert.equal((await events(a)).length, 60);
  assert.equal((await fetch(link)).status, 200);
  for (let i = 2; i < 60; i++) assert.equal((await register()).status, 201);
  assert.equal((await register()).status, 429);
});

test('the publisher directory exposes just a public identifier and supports no registration yet', async (t) => {
  for (const value of ['', 'not-an-id', '123456-fixture.apps.googleusercontent.com']) {
    const server = receiver({}, value);
    await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
    t.after(() => server.close());
    const r = await fetch('http://127.0.0.1:' + server.address().port + '/v2/desktop');
    if (value.startsWith('123456-')) assert.deepEqual(await r.json(), { client_id: value });
    else assert.equal(r.status, 404);
  }
});
