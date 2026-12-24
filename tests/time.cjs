const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
process.env.TZ = 'America/Los_Angeles';
const parse = vm.runInNewContext(
  fs.readFileSync(require.resolve('../ui/time.js'), 'utf8') + '\nparseTimePhrase',
);
const saturday = new Date(2026, 11, 19, 18, 34);
test('Natural scheduling resolves to local clock times and rolls years forward', () => {
  for (const [input, year, month, day, hour, minute = 0] of [
    ['january 4th 10am', 2027, 1, 4, 10],
    ['Jan 4th', 2027, 1, 4, 9],
    ['in 20 days', 2027, 1, 8, 18, 34],
    ['next week', 2026, 12, 21, 9],
    ['Jan 4', 2027, 1, 4, 9],
    ['jan. 4th at 10:30 a.m.', 2027, 1, 4, 10, 30],
    ['Jan 4th, 2027 at 9pm', 2027, 1, 4, 21],
    ['Jan 4, 2027', 2027, 1, 4, 9],
    ['in 20 days at noon', 2027, 1, 8, 12],
    ['in 30 min', 2026, 12, 19, 19, 4],
    ['in 1 hour', 2026, 12, 19, 19, 34],
    ['next week 1pm', 2026, 12, 21, 13],
    ['Monday', 2026, 12, 21, 9],
    ['tomorrow 12am', 2026, 12, 20, 0],
    ['tomorrow 17:30', 2026, 12, 20, 17, 30],
    ['10pm', 2026, 12, 19, 22],
    ['1/4 10am', 2027, 1, 4, 10],
    ['2027-01-04 10am', 2027, 1, 4, 10],
    ['next Friday at 3pm', 2026, 12, 25, 15],
  ])
    assert.equal(+parse(input, saturday), +new Date(year, month - 1, day, hour, minute), input);
});
test('Rejects incomplete, past and nonexistent dates', () => {
  for (const input of [
    'junk',
    'Jan',
    'Feb 30',
    'apr 31st',
    'tomorrow 25:00',
    'Jan 4th 13pm',
    'in 0 days',
    'yesterday',
    'jan 4 2024',
    'next week at',
    '5:63pm',
    'jan 32',
    'tomorrow 7:5am',
    '2027-03-14 2:30am',
  ])
    assert.equal(parse(input, saturday), null, input);
});
test('Calendar days follow the wall clock over DST', () => {
  assert.equal(+parse('in 2 days', new Date(2027, 2, 13, 17, 45)), +new Date(2027, 2, 15, 17, 45));
  assert.equal(+parse('next week', new Date(2027, 0, 4, 10)), +new Date(2027, 0, 11, 9));
});
