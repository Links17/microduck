"""Offscreen MuJoCo viewer for Microduck Studio.

The studio starts `infer_policy.py` through this bridge instead of a desktop
viewer window. The bridge:

* replaces `mujoco.viewer.launch_passive` with an offscreen viewer that keeps a
  snapshot for a render thread,
* replaces `TerminalInput` with a JSON-line command reader on stdin, and
* streams JPEG frames to the studio over TCP.

Protocol
--------
The studio listens on 127.0.0.1 and passes its port as the first argument. For
every frame request the studio sends six little-endian doubles: orbit dx,
orbit dy, pan dx, pan dy, zoom, reset camera. The bridge answers with a 20-byte
header (`<IIdI`: width, height, simulation time, length) followed by that many
bytes of JPEG, encoded here so the studio never converts or encodes pixels.

stdin lines are JSON arrays. `["key", "t"]` toggles policy inference,
`["key", "q"]` quits, and any other command is handed to the viewer's
`control(name, args)` method.
"""

import builtins
import copy
import importlib.util
import io
import json
import queue
import socket
import struct
import sys
import threading
import time as _time
from pathlib import Path

import mujoco
import numpy as np
from PIL import Image

closed = threading.Event()
ready = threading.Event()
render_inputs = queue.Queue(maxsize=1)
active_viewer = None
latest_policy = None

WIDTH = 960
HEIGHT = 540
FPS = 60

port = int(sys.argv.pop(1))
recording_seconds = int(sys.argv.pop(1))
colorway = None
if sys.argv[1].startswith("--colorway="):
    colorway = sys.argv.pop(1).split("=", 1)[1]
script = Path(sys.argv[1]).resolve()
sys.path.insert(0, str(script.parent))
sys.argv = sys.argv[1:]


class PipeInput:
    """A stand-in for `TerminalInput` that reads JSON commands from stdin."""

    def __init__(self):
        self.commands = queue.Queue()
        self.timer = None

    def __enter__(self):
        threading.Thread(target=self._read, daemon=True).start()
        if recording_seconds:
            self.timer = threading.Timer(recording_seconds, self._limit)
            self.timer.daemon = True
            self.timer.start()
        return self

    def __exit__(self, *exc):
        if self.timer is not None:
            self.timer.cancel()

    def _limit(self):
        builtins.print("recording time reached; closing the simulation", flush=True)
        self.commands.put(["key", "q"])

    def _read(self):
        for line in sys.stdin:
            line = line.strip()
            if not line:
                continue
            try:
                command = json.loads(line)
            except json.JSONDecodeError:
                builtins.print(f"ignoring a malformed command: {line}", flush=True)
                continue
            if isinstance(command, list) and command:
                self.commands.put(command)
        self.commands.put(["key", "q"])

    def get_keys(self):
        while True:
            try:
                command, *args = self.commands.get_nowait()
            except queue.Empty:
                return
            if command == "key":
                if not args:
                    continue
                if args[0] == "t":
                    if active_viewer is not None:
                        active_viewer.paused = not active_viewer.paused
                    continue
                yield args[0]
                if args[0] == "q":
                    return
            elif active_viewer is not None:
                active_viewer.control(command, args)


class PolicyClock:
    """`viewer.time`: sleeping follows the viewer's speed multiplier."""

    monotonic = staticmethod(_time.monotonic)
    time = staticmethod(_time.time)

    @staticmethod
    def sleep(seconds):
        viewer = active_viewer
        if viewer is None:
            closed.wait(max(0.0, seconds))
            return
        deadline = viewer.step_start + seconds / max(viewer.speed, 0.05)
        closed.wait(max(0.0, deadline - _time.monotonic()))


class OffscreenViewer:
    """The context manager `infer_policy.py` expects from `launch_passive`."""

    def __init__(self, model, data, **kwargs):
        global active_viewer
        active_viewer = self
        self.model = model
        self.data = data
        self.policy = latest_policy
        self.paused = False
        self.speed = 1.0
        self.push_until = 0.0
        self.push_force = None
        self.push_height = 0.0
        self.step_start = _time.monotonic()
        self.user_scn = mujoco.MjvScene(model, maxgeom=4096)
        self.render_model = copy.copy(model)
        self.snapshot = mujoco.MjData(self.render_model)
        self.snapshot_lock = threading.Lock()
        self.spawn = mujoco.MjData(model)
        mujoco.mj_copyData(self.spawn, model, data)

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return False

    def is_running(self):
        self.step_start = _time.monotonic()
        return not closed.is_set()

    def sync(self):
        with self.snapshot_lock:
            mujoco.mj_copyData(self.snapshot, self.render_model, self.data)
            self.render_model.mat_rgba[:] = self.model.mat_rgba
        if render_inputs.empty():
            trunk_id = getattr(self.policy, "trunk_base_id", 0)
            render_inputs.put_nowait(
                (
                    self.render_model,
                    self.snapshot,
                    trunk_id,
                    self.snapshot_lock,
                )
            )
        ready.set()

    def control(self, command, args):
        policy = self.policy
        if policy is None:
            return
        if command == "drive":
            forward, turn, lateral = args
            policy.set_vel_cmd(forward * 0.3, lateral * 0.3, float(turn))
        elif command == "action":
            self.start_action(*args)
        elif command == "endAction":
            if getattr(policy, "current_policy", None) == "custom" and hasattr(policy, "policies"):
                policy._return_to_base("custom")
            elif getattr(policy, "behavior_mode", None) == "custom":
                policy.behavior_time_left = 0
                policy.update_behavior(0)
        elif command == "speed":
            self.speed = max(0.05, float(args[0]))
        elif command == "push":
            force, height, direction, duration = args
            angle = np.deg2rad(direction)
            self.push_force = np.array(
                [force * np.cos(angle), force * np.sin(angle), 0.0], dtype=np.float64
            )
            self.push_height = height / 100.0
            self.push_until = self.data.time + duration / 1000.0
        elif command == "reset":
            self.reset()
            self.sync()
        elif command == "pose":
            self.adjust_pose(*args)
        elif command == "poseReset":
            policy.head_offset.fill(0)
            policy.body_cmd.fill(0)
            policy._update_command()
        elif command == "colorway" and callable(getattr(policy, "set_colorway", None)):
            policy.set_colorway(args[0])

    def start_action(self, path, seconds):
        import onnxruntime as ort

        policy = self.policy
        try:
            if not getattr(policy, "new_cmd_obs", False) or not hasattr(policy, "trigger_behavior"):
                raise ValueError("the runtime requires unified observations and behavior support")
            if hasattr(policy, "policies"):
                policy.start_custom_policy(path, seconds)
                return
            if policy.behavior_mode is not None:
                raise ValueError("exit the current action first")
            session = ort.InferenceSession(path, providers=["CPUExecutionProvider"])
            inputs, outputs = session.get_inputs(), session.get_outputs()
            if (len(inputs) != 1 or len(outputs) != 1 or inputs[0].shape[-1] != 61
                    or outputs[0].shape[-1] != 14 or policy.n_joints != 14):
                raise ValueError("custom actions require a compatible 61-to-14 policy")
            policy.behavior_sessions["custom"] = session
            policy.behavior_durations["custom"] = seconds or float("inf")
            policy.trigger_behavior("custom")
        except Exception as error:
            print(f"Custom action failed: {error}", flush=True)

    def adjust_pose(self, axis, direction):
        policy = self.policy
        head_axes = {"neck": 0, "headPitch": 1, "headYaw": 2, "headRoll": 3}
        if axis in head_axes:
            index = head_axes[axis]
            policy.head_offset[index] = np.clip(
                policy.head_offset[index] + direction * policy.head_step,
                -policy.head_max,
                policy.head_max,
            )
            policy._update_command()
            return
        body_axis = {
            "bodyHeight": "z",
            "bodyPitch": "pitch",
            "bodyRoll": "roll",
            "bodyYaw": "yaw",
        }[axis]
        step = (
            policy.body_cmd_step_z
            if body_axis == "z"
            else policy.body_cmd_step_angle
        )
        policy.bump_body(body_axis, direction * step)

    def reset(self):
        self.push_force = None
        self.data.xfrc_applied[:] = 0
        policy = self.policy
        if policy is not None and callable(getattr(policy, "reset", None)):
            policy.reset()
            return
        elapsed = self.data.time
        mujoco.mj_copyData(self.data, self.model, self.spawn)
        self.data.time = elapsed
        if getattr(policy, "bam_ctrl", None) is not None:
            policy.bam_ctrl.reset(self.data.qpos)
        if policy is not None:
            policy.last_action.fill(0)
            if policy.action_buffer is not None:
                for action in policy.action_buffer:
                    action.fill(0)
                policy.buffer_index = 0
            policy.head_offset.fill(0)
            policy.body_cmd.fill(0)
            policy.ground_pick_mode = False
            policy.ground_pick_phase = 0
            policy.sit_mode = False
            policy.slope_mode = False
            policy.behavior_mode = None
            policy.behavior_time_left = 0
            if policy.walking_session is not None:
                policy.current_policy = "walking"
                policy.ort_session = policy.walking_session
            elif policy.standing_session is not None:
                policy.current_policy = "standing"
                policy.ort_session = policy.standing_session
            else:
                policy.current_policy = "sit"
                policy.ort_session = policy.sit_session
            policy.set_vel_cmd(0.0, 0.0, 0.0)
            policy.set_position_targets(policy.default_pose)
        mujoco.mj_forward(self.model, self.data)

    def update_force(self):
        if self.push_force is None or self.data.time >= self.push_until:
            return
        body = self.policy.trunk_base_id
        wrench = self.data.xfrc_applied[body]
        wrench[:] = 0
        point = self.data.xpos[body].copy()
        point[2] = self.push_height
        wrench[:3] = self.push_force
        wrench[3:] = np.cross(point - self.data.xipos[body], self.push_force)


request = struct.Struct("<6d")
header = struct.Struct("<IIdI")


def encode_jpeg(rgba):
    """JPEG-encode the RGBA frame with Pillow's libjpeg, not in the studio."""
    image = Image.frombuffer("RGBA", (WIDTH, HEIGHT), rgba, "raw", "RGBA", 0, 1)
    buffer = io.BytesIO()
    image.convert("RGB").save(buffer, format="JPEG", quality=78)
    return buffer.getvalue()


def copy_overlay(target_scene, overlay):
    count = min(overlay.ngeom, target_scene.maxgeom - target_scene.ngeom)
    for index in range(count):
        source = overlay.geoms[index]
        target = target_scene.geoms[target_scene.ngeom + index]
        for name in ("size", "pos", "mat", "rgba"):
            getattr(target, name)[:] = getattr(source, name)
        for name in (
            "type",
            "dataid",
            "objtype",
            "objid",
            "category",
            "matid",
            "texcoord",
            "segid",
            "emission",
            "specular",
            "shininess",
            "reflectance",
            "label",
            "camdist",
            "modelrbound",
            "transparent",
        ):
            setattr(target, name, getattr(source, name))
    target_scene.ngeom += count


def read_request(connection):
    command = bytearray()
    while not closed.is_set():
        try:
            chunk = connection.recv(request.size - len(command))
        except socket.timeout:
            continue
        if not chunk:
            return None
        command.extend(chunk)
        if len(command) == request.size:
            return request.unpack(command)
    return None


def wait_snapshot():
    while not closed.is_set():
        if ready.wait(0.2):
            ready.clear()
            return True
    return False


def serve(connection):
    while not closed.is_set():
        try:
            model, snapshot, trunk_id, snapshot_lock = render_inputs.get(timeout=0.2)
            break
        except queue.Empty:
            continue
    else:
        return
    model.vis.global_.offwidth = max(model.vis.global_.offwidth, WIDTH)
    model.vis.global_.offheight = max(model.vis.global_.offheight, HEIGHT)
    # Every shadow-casting light renders the whole scene into a 4096² shadow
    # map each frame. The key light's shadow carries the scene; a fill light's
    # second one costs about as much as the rest of the frame.
    for light in range(1, model.nlight):
        model.light_castshadow[light] = 0
    renderer = mujoco.Renderer(model, HEIGHT, WIDTH)
    camera = mujoco.MjvCamera()
    mujoco.mjv_defaultFreeCamera(model, camera)
    camera.distance = 0.95
    camera.azimuth = 135.0
    camera.elevation = -20.0
    with snapshot_lock:
        mujoco.mj_forward(model, snapshot)
        previous = snapshot.xpos[trunk_id].copy()
    # The robot does not spawn at the world origin in every scene (the
    # apartment's rooms are elsewhere), so aim at it before the first frame.
    camera.lookat[:] = previous
    actions = mujoco.mjtMouse
    rgba = np.empty((HEIGHT, WIDTH, 4), dtype=np.uint8)
    period = 1.0 / FPS
    next_frame = 0.0

    def render_once(motion):
        nonlocal previous
        orbit_x, orbit_y, pan_x, pan_y, zoom, reset_camera = motion
        with snapshot_lock:
            mujoco.mj_forward(model, snapshot)
            trunk = snapshot.xpos[trunk_id].copy()
            if reset_camera:
                mujoco.mjv_defaultFreeCamera(model, camera)
                camera.distance = 0.95
                camera.azimuth = 135.0
                camera.elevation = -20.0
                camera.lookat[:] = trunk
            else:
                camera.lookat[:] += trunk - previous
            previous = trunk
            renderer.update_scene(snapshot, camera=camera)
            for action, dx, dy in (
                (actions.mjMOUSE_ROTATE_V, orbit_x, orbit_y),
                (actions.mjMOUSE_MOVE_V, pan_x, pan_y),
                (actions.mjMOUSE_ZOOM, 0.0, zoom),
            ):
                if dx or dy:
                    mujoco.mjv_moveCamera(model, action, dx, dy, renderer.scene, camera)
            if orbit_x or orbit_y or pan_x or pan_y or zoom:
                mujoco.mjv_updateCamera(model, snapshot, camera, renderer.scene)
                mujoco.mjv_makeLights(model, snapshot, renderer.scene)
            if active_viewer is not None:
                copy_overlay(renderer.scene, active_viewer.user_scn)
            simulation_time = float(snapshot.time)
        rgb = renderer.render()
        rgba[:, :, :3] = rgb
        rgba[:, :, 3] = 255
        return simulation_time

    while (motion := read_request(connection)) is not None:
        if closed.wait(max(0.0, next_frame - _time.monotonic())):
            return
        if not wait_snapshot():
            return
        start = _time.monotonic()
        simulation_time = render_once(motion)
        jpeg = encode_jpeg(rgba)
        try:
            connection.sendall(header.pack(WIDTH, HEIGHT, simulation_time, len(jpeg)))
            connection.sendall(jpeg)
        except (BrokenPipeError, ConnectionResetError):
            return
        next_frame = max(next_frame + period, start)


def run_simulation(viewer):
    try:
        return viewer.main()
    except BaseException as error:  # keep the reason visible in the studio log
        builtins.print(f"simulation ended: {error!r}", flush=True)
        return 1


def load_viewer(script_path):
    spec = importlib.util.spec_from_file_location("microduck_inference", script_path)
    viewer = importlib.util.module_from_spec(spec)
    viewer.__builtins__ = dict(vars(builtins))
    spec.loader.exec_module(viewer)
    return viewer


def main():
    viewer = load_viewer(script)
    viewer.TerminalInput = PipeInput
    viewer.time = PolicyClock
    viewer.mujoco.viewer.launch_passive = OffscreenViewer
    original_policy = viewer.PolicyInference

    class StudioPolicy(original_policy):
        def __init__(self, *args, **kwargs):
            global latest_policy
            super().__init__(*args, **kwargs)
            self.studio_action_scale = kwargs.get("action_scale")
            latest_policy = self
            if active_viewer is not None:
                active_viewer.policy = self
            if colorway and callable(getattr(self, "set_colorway", None)):
                self.set_colorway(colorway)

        def start_custom_policy(self, path, seconds):
            if not self._can_start("custom"):
                return
            action = viewer.OnnxPolicy(path, "custom")
            if action.width != 61 or action.recurrent:
                raise ValueError("custom actions require a 61-input feedforward ONNX")
            _, _, names, _ = viewer.home()
            action.bind(names, self.default_pose, self.studio_action_scale,
                        calibrated=self.actuator is not None)
            self.policies["custom"] = action
            self.vel_cmd.fill(0)
            self._select("custom")
            self.behavior_time_left = seconds or float("inf")
            print("custom: started", flush=True)

        def _can_start(self, slot):
            if self.current_policy == "custom":
                print("Exit the current action first", flush=True)
                return False
            return super()._can_start(slot)

        def _update_command(self):
            super()._update_command()
            if getattr(self, "current_policy", None) == "custom":
                self.command.fill(0)

        def tick(self, *, enabled=True):
            result = super().tick(enabled=enabled)
            if self.current_policy == "custom" and enabled:
                self.behavior_time_left -= viewer.CONTROL_DT
                if self.behavior_time_left <= 0:
                    self._return_to_base("custom")
            return result

    viewer.PolicyInference = StudioPolicy

    with socket.create_connection(("127.0.0.1", port), timeout=5) as connection:
        connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        connection.settimeout(1)
        worker = threading.Thread(target=run_simulation, args=(viewer,), daemon=True)
        worker.start()

        def watch():
            worker.join()
            closed.set()

        threading.Thread(target=watch, daemon=True).start()
        try:
            serve(connection)
        finally:
            closed.set()
    worker.join(timeout=3)
    return 0


if __name__ == "__main__":
    sys.exit(main())
