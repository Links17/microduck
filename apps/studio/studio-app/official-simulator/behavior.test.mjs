import test from "node:test";
import assert from "node:assert/strict";
import { Trial } from "./behavior.mjs";
const pose = (x, angle = 0, z = 0.12) => [
  x,
  0,
  z,
  Math.cos(angle / 2),
  0,
  Math.sin(angle / 2),
  0,
];
test("a lean and rebound cannot pass a roll, regardless of reward", () => {
  const t = new Trial("roll", pose(0));
  for (let i = 0; i < 250 && !t.done; i++)
    t.observe(pose(0, i < 20 ? i * 0.065 : 0));
  assert.equal(t.result().passed, false);
});
test("sequence measures forward travel only after a full turn and stable recovery", () => {
  const t = new Trial("sequence", pose(0));
  for (let i = 1; i <= 80; i++) t.observe(pose(1, (i * 2 * Math.PI) / 80));
  for (let i = 0; i < 40; i++) t.observe(pose(1));
  assert.equal(t.phase, "walk");
  assert.equal(t.done, false);
  t.observe(pose(2.1));
  assert.equal(t.result().passed, true);
});
test("a second fall fails the sequence", () => {
  const t = new Trial("sequence", pose(0));
  for (let i = 1; i <= 80; i++) t.observe(pose(0, (i * Math.PI) / 40));
  for (let i = 0; i < 40; i++) t.observe(pose(0));
  t.observe(pose(0.5, 2));
  assert.equal(t.result().passed, false);
});
test("a backwards revolution cannot satisfy the forward roll criterion", () => {
  const scorer = new Trial("roll", pose(0));
  for (let i = 1; i <= 80; i++) scorer.observe(pose(0, (-i * Math.PI) / 40));
  for (let i = 0; i < 200 && !scorer.done; i++) scorer.observe(pose(0));
  assert.equal(scorer.result().passed, false);
});
