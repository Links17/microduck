"""Single-GPU behavior cloning from verified 50 Hz Microduck episodes."""

import json
import math
import os
import subprocess
from pathlib import Path

import torch
from torch import nn

from runner import digest, report, transfer, upload


class Actor(nn.Module):
    def __init__(self, obs):
        super().__init__()
        self.register_buffer("center", obs.mean(dim=0))
        self.register_buffer("scale", obs.std(dim=0).clamp_min(0.05))
        self.network = nn.Sequential(
            nn.Linear(61, 256),
            nn.ELU(),
            nn.Linear(256, 128),
            nn.ELU(),
            nn.Linear(128, 14),
        )

    def forward(self, obs):
        return self.network(((obs - self.center) / self.scale).clamp(-10, 10))


def tensors(episodes):
    frames = [frame for episode in episodes for frame in episode["frames"]]
    obs = torch.tensor([f["obs"] for f in frames], device="cuda", dtype=torch.float32)
    target = torch.tensor(
        [f.get("expert", f["action"]) for f in frames],
        device="cuda",
        dtype=torch.float32,
    )
    return obs, target


def train(spec):
    source = Path("demonstration.json")
    transfer("demonstration", "-o", str(source))
    if digest(source) != spec["demonstration"]:
        raise ValueError("Demonstration checksum mismatch")
    episodes = json.loads(source.read_bytes())["episodes"]
    torch.manual_seed(1)
    inputs, labels = tensors(episodes[:-1])
    held, targets = tensors(episodes[-1:])
    actor = Actor(inputs).cuda()
    optimizer = torch.optim.AdamW(actor.parameters(), lr=0.001)
    checkpoint = Path("checkpoint.pt")
    if spec.get("parent_job"):
        transfer("parent-checkpoint", "-o", str(checkpoint))
        if digest(checkpoint) != spec["checkpoint_sha"]:
            raise ValueError("Parent checkpoint checksum mismatch")
        parent = torch.load(checkpoint, weights_only=True)
        actor.load_state_dict(parent["actor"])
        optimizer.load_state_dict(parent["optimizer"])
    report("training", "Fitting recorded motor actions")
    for epoch in range(1, spec["iterations"] + 1):
        for batch in torch.randperm(len(inputs), device="cuda").split(128):
            loss = nn.functional.mse_loss(actor(inputs[batch]), labels[batch])
            optimizer.zero_grad()
            loss.backward()
            optimizer.step()
        if epoch == 1 or epoch % 25 == 0 or epoch == spec["iterations"]:
            with torch.no_grad():
                validation = nn.functional.mse_loss(actor(held), targets).item()
            if not math.isfinite(validation):
                raise ValueError("Non-finite held-out action loss")
            report("training", f"Held-out action MSE {validation:.6f}", epoch)
    report("saving", f"Held-out action MSE {validation:.6f}", spec["iterations"])
    torch.save(
        {
            "actor": actor.state_dict(),
            "optimizer": optimizer.state_dict(),
            "trainer": spec["trainer"],
        },
        checkpoint,
    )
    upload("checkpoint.pt", checkpoint)
    path = Path("policy.onnx")
    actor.cpu().eval()
    torch.onnx.export(
        actor,
        torch.zeros(1, 61),
        str(path),
        input_names=["obs"],
        output_names=["actions"],
        opset_version=17,
        dynamo=False,
    )
    import onnx

    model = onnx.load(str(path))
    onnx.helper.set_model_props(
        model,
        {
            "task": spec["task"],
            "demonstration": spec["demonstration"],
            "trainer": spec["trainer"],
        },
    )
    onnx.checker.check_model(model)
    onnx.save(model, str(path))
    upload("policy.onnx", path)
    report(
        "completed",
        f"Verified ONNX · held-out action MSE {validation:.6f}",
        spec["iterations"],
    )


if __name__ == "__main__":
    try:
        train(json.loads(os.environ["IMITATION_SPEC"]))
    except subprocess.CalledProcessError as error:
        raise SystemExit(f"Artifact transfer failed ({error.returncode})") from None
