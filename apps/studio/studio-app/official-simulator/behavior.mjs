// Coordinates are MuJoCo metres, wxyz and Z-up. One observation per 20 ms.
export const version = "microduck-alpha-a0d6bdc-lab-v1";
const limits = { roll: 200, stand: 300, walk: 500, sit: 150, rise: 200 };
function axes(q) {
  const [w, x, y, z] = q.slice(3, 7);
  return {
    up: 1 - 2 * (x * x + y * y),
    forward: [
      1 - 2 * (y * y + z * z),
      2 * (x * y + w * z),
      2 * (x * z - w * y),
    ],
  };
}
export class Trial {
  constructor(task, q) {
    this.task = task;
    this.phase = task === "sequence" ? "roll" : task;
    this.total = 0;
    this.tick = 0;
    this.stable = 0;
    this.rotation = 0;
    this.angle = 0;
    this.inverted = false;
    this.done = false;
    this.reason = "";
    this.stages = [];
    this.height = q[2];
    this.origin = q.slice(0, 2);
    this.heading = axes(q).forward.slice(0, 2);
    const length = Math.hypot(...this.heading);
    this.heading = this.heading.map((v) => v / length);
  }
  transition(next) {
    this.stages.push({ phase: this.phase, ticks: this.tick });
    this.phase = next;
    this.stable = this.tick = 0;
    this.done = next === "complete";
  }
  fail(reason) {
    this.done = true;
    this.reason = reason;
  }
  observe(q) {
    if (this.done) return;
    this.tick++;
    this.total++;
    if (q.some((v) => !Number.isFinite(v))) return this.fail("nonfinite");
    const { up, forward } = axes(q);
    const upright = up > 0.85 && q[2] >= 0.085;
    switch (this.phase) {
      case "roll": {
        const angle = Math.atan2(
          forward[2],
          forward[0] * this.heading[0] + forward[1] * this.heading[1],
        );
        this.rotation += Math.atan2(
          Math.sin(angle - this.angle),
          Math.cos(angle - this.angle),
        );
        this.angle = angle;
        this.inverted ||= up < -0.55;
        if (
          this.inverted &&
          this.rotation < -Math.PI * 1.75 &&
          up > 0.65
        )
          this.transition("stand");
        break;
      }
      case "sit":
        this.stable =
          q[2] < this.height - 0.018 && up > 0.65 ? this.stable + 1 : 0;
        if (this.stable >= 15) this.transition("rise");
        break;
      case "stand":
      case "rise":
        this.stable = upright ? this.stable + 1 : 0;
        if (this.stable >= 25) {
          this.origin = q.slice(0, 2);
          this.transition(this.task === "sequence" ? "walk" : "complete");
        }
        break;
      case "walk": {
        if (up < 0.5 || q[2] < 0.06) return this.fail("fall");
        const dx = q[0] - this.origin[0],
          dy = q[1] - this.origin[1];
        this.distance = dx * this.heading[0] + dy * this.heading[1];
        this.deviation = Math.abs(dy * this.heading[0] - dx * this.heading[1]);
        if (this.distance >= 1 && this.deviation <= 0.25 && upright)
          this.transition("complete");
        break;
      }
    }
    if (!this.done && this.tick >= limits[this.phase]) this.fail("timeout");
  }
  result() {
    return {
      passed: this.phase === "complete",
      phase: this.phase,
      reason: this.reason,
      seconds: this.total / 50,
      stages: this.stages,
      distance: this.distance ?? 0,
      deviation: this.deviation ?? 0,
      rotation: this.rotation,
    };
  }
}
