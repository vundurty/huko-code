const test = require('node:test');
const assert = require('node:assert');
const { quote, volumeBreak } = require('../server/pricing');

test('small jobs pay the minimum margin', () => {
  assert.ok(quote({ sheets: 10 }) > 18);
});

test('bigger jobs get a volume break', () => {
  assert.ok(volumeBreak(30000) < volumeBreak(600));
});

test('rejects nonsense', () => {
  assert.throws(() => quote({ sheets: -3 }));
});
