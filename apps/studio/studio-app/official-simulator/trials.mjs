import { Trial, version } from "./behavior.mjs";
export const heldOut = [37, 73, 109];
export const tasks = {
  walk: "Mjlab-Velocity-Flat-MicroDuck",
  roll: "Mjlab-Roulade-Flat-MicroDuck",
  sit: "Mjlab-SitStand-Flat-MicroDuck",
  sequence: "Studio-RollStandWalk-Alpha-v1",
};
export const imitationTasks = {
  walk: "Studio-ImitateWalk-Alpha-v1",
  sequence: tasks.sequence,
};
const phaseSlots = {
  roll: "roll",
  stand: "stand",
  walk: "walk",
  sit: "sitstand",
  rise: "sitstand",
};
const phaseCodes = { roll: -1, stand: 0, walk: 1 };
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
export async function trial(
  sim,
  task,
  seed,
  {
    session = null,
    record = false,
    corrections = false,
    signal,
    pace = false,
  } = {},
) {
  const initial = sim.lab.reset(seed),
    scorer = new Trial(task, initial);
  const frames = [],
    poses = [initial];
  session?.reset?.();
  while (!scorer.done) {
    signal?.throwIfAborted();
    const phase = scorer.phase,
      slot = phaseSlots[phase];
    // A roll candidate owns the roll; the reference get-up policy handles the landing.
    const useCandidate =
      session &&
      (!corrections || (scorer.total + seed) % 24 < 4 + (seed % 14)) &&
      (task === "sequence" || task !== "roll" || phase === "roll");
    const policy = useCandidate ? session : sim.sessions[slot];
    const code = task === "sequence" ? phaseCodes[phase] : 0;
    const [w, x, y, z] = poses.at(-1).slice(3, 7);
    const yaw = Math.atan2(2 * (w * z + x * y), 1 - 2 * (y * y + z * z));
    const error = Math.atan2(scorer.heading[1], scorer.heading[0]) - yaw;
    const turn = Math.atan2(Math.sin(error), Math.cos(error));
    const command =
      phase === "walk"
        ? [
            0.42 * Math.max(0, Math.cos(turn)),
            0,
            Math.max(-1, Math.min(1, 2 * turn)),
          ]
        : [phase === "sit" ? 1 : 0, 0, 0];
    const frame = await sim.lab.tick(policy, command, useCandidate ? code : 0);
    poses.push(frame.pose);
    if (record) {
      let expert;
      if (corrections && useCandidate) {
        const reference = sim.sessions[slot];
        const input = Float32Array.from(frame.obs);
        input[60] = 0;
        const feedback = await reference.run({
          [reference.inputNames[0]]: new sim.ort.Tensor(
            "float32",
            input,
            [1, 61],
          ),
        });
        expert = Array.from(feedback[reference.outputNames[0]].data);
      }
      frame.obs[60] = code;
      frames.push({
        tick: frames.length,
        phase,
        obs: frame.obs,
        action: frame.action,
        ...(expert ? { expert } : {}),
      });
    }
    scorer.observe(frame.pose);
    if (pace || scorer.total % 20 === 0) await pause(pace ? 20 : 0);
  }
  return { version, task, seed, initial, poses, frames, ...scorer.result() };
}
export async function replay(sim, episode, signal) {
  for (const q of episode.poses) {
    signal.throwIfAborted();
    sim.lab.pose(q);
    await pause(20);
  }
}
