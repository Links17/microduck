"""Single-GPU behavior cloning from verified 50 Hz Microduck episodes."""

import base64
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


class ReferenceActor(nn.Module):
    """The exact pinned alpha MLP; normalization and actuator order are part of the model."""

    def __init__(self, encoded):
        super().__init__()
        import onnx
        from onnx import numpy_helper

        graph = onnx.load_from_string(base64.b64decode(encoded, validate=True)).graph
        weights = {
            x.name: torch.from_numpy(numpy_helper.to_array(x).copy())
            for x in graph.initializer
        }
        self.register_buffer("center", weights["obs_normalizer._mean"])
        self.register_buffer("scale", weights["onnx::Div_24"])
        blocks = []
        for i in (0, 2, 4, 6):
            w = weights[f"mlp.{i}.weight"]
            layer = nn.Linear(w.shape[1], w.shape[0])
            layer.load_state_dict({"weight": w, "bias": weights[f"mlp.{i}.bias"]})
            blocks.append(layer)
            if i != 6:
                blocks.append(nn.ELU())
        self.layers = nn.Sequential(*blocks)
        self.requires_grad_(False)

    def forward(self, obs):
        return self.layers((obs - self.center) / self.scale)


class TransferActor(nn.Module):
    """Learn phase selection and a motor correction around verified reference skills."""

    def __init__(self, references):
        super().__init__()
        order = ["roll", "stand", "walk"] if "roll" in references else ["walk"]
        self.experts = nn.ModuleList(
            [ReferenceActor(references[name]) for name in order]
        )
        self.gate = nn.Linear(3, len(order))
        self.adjust = nn.Linear(14, 14)
        nn.init.zeros_(self.gate.weight)
        nn.init.zeros_(self.gate.bias)
        nn.init.zeros_(self.adjust.weight)
        nn.init.zeros_(self.adjust.bias)
        self.register_buffer("centers", torch.tensor([-1.0, 0.0, 1.0]))

    def logits(self, obs):
        # Radial features encode adjacent phases continuously. Supervision learns the assignment.
        features = torch.exp(-4 * (obs[:, -1:] - self.centers) ** 2)
        return self.gate(features)

    def forward(self, obs):
        commands = torch.cat([obs[:, :-1], torch.zeros_like(obs[:, -1:])], dim=1)
        actions = torch.stack([expert(commands) for expert in self.experts], dim=1)
        weights = (self.logits(obs) * 8).softmax(dim=1).unsqueeze(-1)
        base = (weights * actions).sum(dim=1)
        return base + 0.05 * self.adjust(base).tanh()

    def training_loss(self, obs, labels):
        loss = nn.functional.mse_loss(self(obs), labels)
        if len(self.experts) > 1:
            phase = (obs[:, -1] + 1).long()
            loss = loss + nn.functional.cross_entropy(self.logits(obs) * 8, phase)
        return loss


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
    dataset = json.loads(source.read_bytes())
    episodes = dataset["episodes"]
    torch.manual_seed(1)
    inputs, labels = tensors(episodes[:-1])
    held, targets = tensors(episodes[-1:])
    references = dataset.get("references")
    actor = (TransferActor(references) if references else Actor(inputs)).cuda()
    optimizer = torch.optim.AdamW(actor.parameters(), lr=0.005 if references else 0.001)
    checkpoint = Path("checkpoint.pt")
    if spec.get("continue_saving") and checkpoint.is_file():
        saved = torch.load(checkpoint, weights_only=True)
        actor.load_state_dict(saved["actor"])
        with torch.no_grad():
            validation = nn.functional.mse_loss(actor(held), targets).item()
    else:
        if spec.get("parent_job"):
            parent_file = Path("parent.pt")
            transfer("parent-checkpoint", "-o", str(parent_file))
            if digest(parent_file) != spec["checkpoint_sha"]:
                raise ValueError("Parent checkpoint checksum mismatch")
            parent = torch.load(parent_file, weights_only=True)
            actor.load_state_dict(parent["actor"])
            optimizer.load_state_dict(parent["optimizer"])
        report("training", "Fitting recorded motor actions")
        for epoch in range(1, spec["iterations"] + 1):
            for batch in torch.randperm(len(inputs), device="cuda").split(128):
                loss = (
                    actor.training_loss(inputs[batch], labels[batch])
                    if references
                    else nn.functional.mse_loss(actor(inputs[batch]), labels[batch])
                )
                optimizer.zero_grad()
                loss.backward()
                optimizer.step()
            if epoch == 1 or epoch % 25 == 0 or epoch == spec["iterations"]:
                with torch.no_grad():
                    validation = nn.functional.mse_loss(actor(held), targets).item()
                if not math.isfinite(validation):
                    raise ValueError("Non-finite held-out action loss")
                report("training", f"Held-out action MSE {validation:.6f}", epoch)
        torch.save(
            {
                "actor": actor.state_dict(),
                "optimizer": optimizer.state_dict(),
                "trainer": spec["trainer"],
                "validation": validation,
            },
            checkpoint.with_suffix(".partial"),
        )
        checkpoint.with_suffix(".partial").replace(checkpoint)
    report("saving", f"Held-out action MSE {validation:.6f}", spec["iterations"])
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
