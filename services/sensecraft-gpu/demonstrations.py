"""Owner-scoped demonstration snapshots, recorded at the alpha controller's 50 Hz."""

import hashlib
from contextlib import closing
from typing import Annotated, Literal

from fastapi import APIRouter, Header, HTTPException, Request
from pydantic import BaseModel, Field, FiniteFloat, ValidationError, model_validator

VERSION = "microduck-alpha-a0d6bdc-lab-v1"
WALK = "Studio-ImitateWalk-Alpha-v1"
SEQUENCE = "Studio-RollStandWalk-Alpha-v1"
TASKS = {WALK: "walk", SEQUENCE: "sequence"}


SampleValue = Annotated[FiniteFloat, Field(ge=-10000, le=10000)]


class Frame(BaseModel):
    expert: Annotated[list[SampleValue], Field(min_length=14, max_length=14)] | None = (
        None
    )
    tick: int = Field(ge=0)
    phase: Literal["walk", "roll", "stand"]
    obs: Annotated[list[SampleValue], Field(min_length=61, max_length=61)]
    action: Annotated[list[SampleValue], Field(min_length=14, max_length=14)]


class Episode(BaseModel):
    seed: int = Field(ge=0, le=2**31 - 1)
    initial: list[SampleValue] = Field(min_length=21, max_length=128)
    frames: list[Frame] = Field(min_length=32, max_length=1200)


class Dataset(BaseModel):
    version: Literal["microduck-alpha-a0d6bdc-lab-v1"]
    task: Literal["walk", "sequence"]
    episodes: list[Episode] = Field(min_length=2, max_length=16)

    @model_validator(mode="after")
    def validate_episodes(self):
        seeds = {e.seed for e in self.episodes}
        if len(seeds) != len(self.episodes) or seeds.intersection({37, 73, 109}):
            raise ValueError(
                "Use distinct demonstration seeds outside the evaluation set"
            )
        for episode in self.episodes:
            phases = []
            for tick, frame in enumerate(episode.frames):
                if frame.tick != tick:
                    raise ValueError("Missing control tick")
                if not phases or phases[-1] != frame.phase:
                    phases.append(frame.phase)
                code = (
                    {"roll": -1, "stand": 0, "walk": 1}[frame.phase]
                    if self.task == "sequence"
                    else 0
                )
                if frame.obs[-1] != code:
                    raise ValueError("Phase observation mismatch")
            if phases != (
                ["walk"] if self.task == "walk" else ["roll", "stand", "walk"]
            ):
                raise ValueError("Incompatible demonstration phases")
        return self


def routes(s):
    router = APIRouter()

    @router.post("/v1/demonstrations")
    async def save(request: Request, authorization: str = Header()):
        owner = s.user(authorization)
        body = bytearray()
        async for chunk in request.stream():
            if len(body) + len(chunk) > 24 * 1024 * 1024:
                raise HTTPException(413)
            body.extend(chunk)
        try:
            dataset = Dataset.model_validate_json(bytes(body))
        except ValidationError as exc:
            raise HTTPException(
                422, exc.errors(include_input=False, include_context=False)
            )
        payload = dataset.model_dump_json(exclude_none=True).encode()
        digest = hashlib.sha256(payload).hexdigest()
        with closing(s.db()) as db, db:
            db.execute(
                "INSERT OR IGNORE INTO demonstrations VALUES(?,?,?,?)",
                (owner, digest, dataset.task, payload),
            )
        return {"id": digest}

    return router
