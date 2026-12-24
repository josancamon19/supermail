// Optional UI benchmark for --serve-demo PORT 100000. No real account or network sync.
const { chromium } = require('playwright');
const assert = require('node:assert/strict');

async function main() {
  const port = Number(process.argv[2] || 4180);
  assert(Number.isInteger(port) && port > 0 && port <= 65535);
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage({ viewport: { width: 1280, height: 840 } });
    const errors = [];
    page.on('pageerror', (e) => errors.push(e.message));
    await page.goto(`http://127.0.0.1:${port}/`);
    await page.waitForSelector('#row-0');
    assert.match(await page.locator('#sidebar').innerText(), /Demo mailbox/i);
    await page.keyboard.press('/');
    const result = await page.evaluate(async () => {
      const input = document.querySelector('#search');
      const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));
      const untilResult = (expected) =>
        new Promise((resolve, reject) => {
          const observer = new MutationObserver(() => {
            if (document.querySelector('#row-0 .subject')?.textContent !== expected) return;
            observer.disconnect();
            clearTimeout(timer);
            resolve();
          });
          const timer = setTimeout(() => {
            observer.disconnect();
            reject(new Error('Missing expected search result. Check the demo fixture.'));
          }, 5000);
          observer.observe(document.querySelector('#list'), { subtree: true, childList: true });
        });
      const dom = [],
        nextFrame = [];
      for (let i = 0; i < 40; i++) {
        const broad = i % 2 === 0;
        const ready = untilResult(broad ? 'Review 0' : 'Launch notes for Friday');
        await frame();
        const start = performance.now();
        input.value = broad ? 'subject:review from:writer' : 'subject:launch';
        input.dispatchEvent(new Event('input', { bubbles: true }));
        await ready;
        document.body.getBoundingClientRect();
        const elapsed = performance.now() - start;
        await frame();
        if (i >= 4) {
          dom.push(elapsed);
          nextFrame.push(performance.now() - start);
        }
      }
      function stats(times) {
        times.sort((a, b) => a - b);
        return Object.fromEntries(
          [50, 95, 99].map((n) => [
            'p' + n,
            Number(times[Math.ceil((times.length * n) / 100) - 1].toFixed(2)),
          ]),
        );
      }
      return { samples: dom.length, domMs: stats(dom), nextFrameMs: stats(nextFrame) };
    });
    assert.deepEqual(errors, []);
    console.log(JSON.stringify(result));
  } finally {
    await browser.close();
  }
}
main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
