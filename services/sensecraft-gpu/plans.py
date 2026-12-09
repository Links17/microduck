"""Saved user goals for the three standard Microduck teaching tasks."""

import hashlib
import json
import re
import unicodedata
from contextlib import closing

from fastapi import APIRouter, Header, HTTPException
from pydantic import BaseModel, Field


class Goal(BaseModel):
    goal: str = Field(min_length=1, max_length=500)


# Match whole instructions. Unmodelled constraints must survive as unsupported goals.
BEHAVIORS = (
    (
        "Studio-RollStandWalk-Alpha-v1",
        r"(?:翻滚(?:一次)?(?:后|然后|再)(?:自己)?(?:站起来|站稳|起身)[,，、 ]*(?:然后|再|接着)?(?:向前|往前)?走(?:一|1)米|roll(?: forward)?[, ]+(?:then )?stand up[, ]+(?:and |then )?walk(?: forward)? (?:one|1) met(?:er|re))",
    ),
    (
        "Mjlab-Roulade-Flat-MicroDuck",
        r"(?:翻滚(?:一次)?|向前翻滚|前滚翻|打个滚|roll|roll forward|(?:do a )?forward roll)",
    ),
    (
        "Mjlab-SitStand-Flat-MicroDuck",
        r"(?:坐下(?:再|然后|并)?(?:起身|站起(?:来)?)|坐站|sit and stand|sit down (?:and |then )?stand up)",
    ),
    (
        "Mjlab-Velocity-Flat-MicroDuck",
        r"(?:行走|走路|向前走|往前走|前进|walk|walk forward)",
    ),
)


def interpret(goal, tasks):
    text = (
        unicodedata.normalize("NFKC", goal).casefold().strip().rstrip("。.!！").strip()
    )
    text = re.sub(
        r"^(?:请)?(?:教(?:会)?|让)?(?:小?鸭子)?(?:学会)?(?:在平地上?)?", "", text
    )
    text = re.sub(
        r"^(?:please |teach (?:the |my )?duck to |make (?:the |my )?duck )", "", text
    )
    return next(
        (
            task
            for task, pattern in BEHAVIORS
            if task in tasks and re.fullmatch(pattern, text)
        ),
        None,
    )


def plan_for(s, owner, goal):
    goal = goal.strip()
    if not goal:
        raise HTTPException(422, "Enter a training goal")
    task = interpret(goal, s.tasks)
    data = json.dumps([owner, goal, task, s.digest], ensure_ascii=False)
    return {
        "id": hashlib.sha256(data.encode()).hexdigest(),
        "goal": goal,
        "task": task,
        "bundle": s.digest,
    }


def require_plan(db, owner, plan_id, task, digest):
    row = db.execute(
        "SELECT task,bundle FROM plans WHERE id=? AND owner=?", (plan_id, owner)
    ).fetchone()
    if not row:
        raise HTTPException(404, "Plan not found")
    if row["task"] != task or row["bundle"] != digest:
        raise HTTPException(
            409,
            "Resolve the goal against the current training catalog before submitting",
        )


def routes(s):
    router = APIRouter(prefix="/v1/plans")

    @router.post("/resolve")
    def resolve(request: Goal, authorization: str = Header()):
        return plan_for(s, s.user(authorization), request.goal)

    @router.post("")
    def save(request: Goal, authorization: str = Header()):
        owner = s.user(authorization)
        plan = plan_for(s, owner, request.goal)
        with closing(s.db()) as db, db:
            db.execute(
                "INSERT OR IGNORE INTO plans(id,owner,goal,task,bundle) VALUES(?,?,?,?,?)",
                (plan["id"], owner, plan["goal"], plan["task"], plan["bundle"]),
            )
        return plan

    @router.get("")
    def saved(authorization: str = Header()):
        owner = s.user(authorization)
        with closing(s.db()) as db:
            return [
                dict(row)
                for row in db.execute(
                    "SELECT id,goal,task,bundle FROM plans WHERE owner=? ORDER BY rowid DESC",
                    (owner,),
                )
            ]

    return router
