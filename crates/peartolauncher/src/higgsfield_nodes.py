"""Higgsfield through the signed-in PeartoLauncher MCP bridge."""

import hashlib
import io
import json
import os
import re
import sqlite3
import subprocess
import time
from contextlib import closing
from pathlib import Path
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, build_opener

import comfy.model_management
import numpy as np
import torch
from comfy_api.latest import InputImpl
from PIL import Image, ImageOps


class Mcp:
    def __enter__(self):
        launcher = os.environ.get("PEARTO_HIGGSFIELD_LAUNCHER")
        data = os.environ.get("PEARTO_HIGGSFIELD_DATA")
        if not launcher or not data:
            raise RuntimeError("Open ComfyUI from PeartoLauncher.")
        self.process = subprocess.Popen(
            [launcher, "--higgsfield-mcp", data],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            text=True, encoding="utf-8", creationflags=subprocess.CREATE_NO_WINDOW,
        )
        self.number = 0
        try:
            self.rpc("initialize", {
                "protocolVersion": "2025-03-26", "capabilities": {},
                "clientInfo": {"name": "PeartoLauncher ComfyUI", "version": "1.0"},
            })
            self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})
            return self
        except BaseException:
            self.__exit__(None, None, None)
            raise

    def __exit__(self, *_):
        self.process.stdin.close()
        try:
            self.process.wait(timeout=2)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
        self.process.stdout.close()

    def send(self, payload):
        self.process.stdin.write(json.dumps(payload) + "\n")
        self.process.stdin.flush()

    def rpc(self, method, params):
        self.number += 1
        self.send({"jsonrpc": "2.0", "id": self.number, "method": method, "params": params})
        reply = self.process.stdout.readline(4 * 1024 * 1024)
        if not reply.endswith("\n"):
            raise RuntimeError("Incomplete response from the Higgsfield bridge.")
        message = json.loads(reply)
        if message.get("id") != self.number or "error" in message:
            raise RuntimeError(message.get("error", {}).get("message", "Unexpected MCP response."))
        return message["result"]

    def call(self, name, arguments):
        reply = self.rpc("tools/call", {"name": name, "arguments": arguments})
        if reply.get("isError") is True:
            raise RuntimeError("Higgsfield rejected the request. Check your account, model, and parameters.")
        data = [reply.get("structuredContent")]
        for item in reply.get("content", []):
            if item.get("type") == "text":
                try:
                    data.append(json.loads(item.get("text", "")))
                except ValueError:
                    continue
            elif item.get("type") == "resource_link":
                data.append({"url": item.get("uri")})
        return data


def objects(data):
    if isinstance(data, dict):
        yield data
        for key, value in data.items():
            if key not in {"input", "inputs", "params", "medias", "metadata", "references"}:
                yield from objects(value)
    elif isinstance(data, list):
        for item in data:
            yield from objects(item)


def find_id(data, fields):
    for obj in objects(data):
        for field in fields:
            value = obj.get(field)
            if isinstance(value, str) and re.fullmatch(r"[a-zA-Z0-9_-]{5,150}", value):
                return value
    return None


def quote(mcp, tool, params):
    tools = mcp.rpc("tools/list", {}).get("tools", [])
    tool_schema = next((item.get("inputSchema", {}) for item in tools if item.get("name") == tool), {})
    properties = tool_schema.get("properties", {})
    if properties.get("get_cost", {}).get("type") == "boolean":
        request = {"params": params, "get_cost": True}
    elif properties.get("params", {}).get("properties", {}).get("get_cost", {}).get("type") == "boolean":
        request = {"params": {**params, "get_cost": True}}
    else:
        raise RuntimeError("Higgsfield does not offer a free estimate for this tool.")
    data = mcp.call(tool, request)
    for row in objects(data):
        for key in ("credits", "cost_credits", "estimated_credits", "cost_in_credits"):
            value = row.get(key)
            if type(value) in (int, float) and 0 <= value < float("inf"):
                return value
    raise RuntimeError("Higgsfield did not return a verifiable credit cost.")


def submit(mcp, tool, params, request_number, approved, credit_limit):
    folder = Path(os.environ["PEARTO_HIGGSFIELD_DATA"]) / "Apps" / "higgsfield"
    folder.mkdir(parents=True, exist_ok=True)
    identity = json.dumps([tool, request_number, params], sort_keys=True, ensure_ascii=False)
    key = hashlib.sha256(identity.encode()).hexdigest()
    with closing(sqlite3.connect(folder / "comfy-jobs.sqlite3")) as db, db:
        db.execute("CREATE TABLE IF NOT EXISTS jobs (request TEXT PRIMARY KEY, job_id TEXT)")
        row = db.execute("SELECT job_id FROM jobs WHERE request = ?", (key,)).fetchone()
        if row:
            if row[0]:
                return row[0]
            raise RuntimeError("The previous submission has an unknown outcome. Check Higgsfield Assets for the job ID before trying again.")
        if not approved:
            raise RuntimeError("Enable Authorize Credits to authorize Higgsfield generation.")
        if credit_limit > 0:
            cost = quote(mcp, tool, params)
            if cost > credit_limit:
                raise RuntimeError(f"The estimate of {cost:g} credits exceeds the limit of {credit_limit}.")
        # Reserve this request before sending it. An ambiguous failure must
        # never submit again just because ComfyUI re-runs the workflow.
        added = db.execute("INSERT OR IGNORE INTO jobs VALUES (?, NULL)", (key,)).rowcount
        db.commit()
        if not added:
            raise RuntimeError("This Higgsfield request is already in progress.")
        result = mcp.call(tool, {"params": params})
        job = find_id(result, ("jobId", "job_id", "id"))
        if not job:
            raise RuntimeError("Higgsfield did not return a job ID. Check Assets before trying again.")
        db.execute("UPDATE jobs SET job_id = ? WHERE request = ?", (job, key))
        return job


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *_args, **_kwargs):
        raise RuntimeError("Higgsfield file redirect rejected.")


def trusted_url(value):
    if not isinstance(value, str):
        return False
    try:
        url = urlsplit(value)
        host = url.hostname or ""
        return (
            url.scheme == "https" and url.port in (None, 443)
            and url.username is None and url.password is None
            and (host.endswith(".higgsfield.ai") or host == "d20rwh69pn04qo.cloudfront.net"
                 or host.endswith(".higgs.ai"))
        )
    except ValueError:
        return False


def download(data, kind):
    kinds = {"image": (".png", ".jpeg", ".jpg", ".webp", ".avif"),
             "video": (".mp4", ".webm", ".mov")}
    for row in objects(data):
        for field in ("url", "download_url", "output_url", f"{kind}_url"):
            value = row.get(field)
            if not trusted_url(value) or not urlsplit(value).path.lower().endswith(kinds[kind]):
                continue
            limit = 40 * 1024 * 1024 if kind == "image" else 250 * 1024 * 1024
            with build_opener(NoRedirect).open(value, timeout=45) as response:
                content_type = response.headers.get_content_type()
                if not content_type.startswith(f"{kind}/") and content_type != "application/octet-stream":
                    continue
                body = response.read(limit + 1)
            if len(body) > limit:
                raise RuntimeError("The Higgsfield result exceeds the download limit.")
            return io.BytesIO(body)
    raise RuntimeError("The Higgsfield result has no downloadable file from a recognized host.")


def wait_for_job(mcp, job, kind):
    deadline = time.monotonic() + 900
    errors = 0
    while time.monotonic() < deadline:
        comfy.model_management.throw_exception_if_processing_interrupted()
        try:
            status = mcp.call("job_status", {"jobId": job, "sync": True})
        except (RuntimeError, OSError):
            errors += 1
            if errors == 3:
                raise RuntimeError(f"Connection interrupted. Resume with Higgsfield job ID {job}.")
            time.sleep(4)
            continue
        errors = 0
        states = {
            str(row.get("status", row.get("state", ""))).lower()
            for row in objects(status)
        }
        if states & {"failed", "error", "cancelled", "canceled", "nsfw"}:
            raise RuntimeError(f"Higgsfield generation failed. Job ID {job}.")
        if states & {"complete", "completed", "succeeded", "success"}:
            try:
                return download(status, kind)
            except RuntimeError:
                return download(mcp.call("job_display", {"id": job}), kind)
        time.sleep(4)
    raise RuntimeError(f"Generation is still in progress. Resume with Higgsfield job ID {job}.")


class HiggsfieldMedia:
    CATEGORY = "PeartoLauncher/Higgsfield"
    FUNCTION = "generate"

    @classmethod
    def INPUT_TYPES(cls):
        return {
            "required": {
                "model_id": ("STRING", {"default": "", "display_name": "Model ID"}),
                "prompt": ("STRING", {"multiline": True, "default": "", "display_name": "Prompt"}),
                "autorizza_crediti": ("BOOLEAN", {"default": False, "display_name": "Authorize Credits"}),
                "numero_richiesta": ("INT", {"default": 0, "min": 0, "max": 2147483647, "display_name": "Request Number"}),
            },
            "optional": {
                "parametri_modello": ("STRING", {"multiline": True, "default": "{}", "display_name": "Model Parameters"}),
                "id_media_riferimento": ("STRING", {"default": "", "display_name": "Reference Media ID"}),
                "riprendi_job": ("STRING", {"default": "", "display_name": "Resume Job ID"}),
                "limite_crediti": ("INT", {"default": 0, "min": 0, "max": 100000, "display_name": "Credit Limit"}),
            },
        }

    def generate(self, model_id, prompt, autorizza_crediti, numero_richiesta, parametri_modello="{}",
                 id_media_riferimento="", riprendi_job="", limite_crediti=0):
        job = riprendi_job.strip()
        if job and not re.fullmatch(r"[a-zA-Z0-9_-]{5,150}", job):
            raise ValueError("Invalid Higgsfield job ID.")
        params = json.loads(parametri_modello)
        if not isinstance(params, dict) or {"get_cost", "count", "model", "prompt", "medias"} & params.keys():
            raise ValueError("Enter a JSON object with the model parameters.")
        if not job and (not model_id.strip() or not prompt.strip()):
            raise ValueError("Enter the Higgsfield model ID and prompt.")
        params.update(model=model_id.strip(), prompt=prompt.strip(), count=1)
        if id_media_riferimento.strip():
            params["medias"] = [{"value": id_media_riferimento.strip(),
                                 "role": "image" if self.KIND == "image" else "start_image"}]
        with Mcp() as mcp:
            if not job:
                job = submit(mcp, f"generate_{self.KIND}", params, numero_richiesta,
                             autorizza_crediti, limite_crediti)
            print(f"Higgsfield job {job}", flush=True)
            media = wait_for_job(mcp, job, self.KIND)
        if self.KIND == "image":
            with Image.open(media) as image:
                pixels = np.asarray(ImageOps.exif_transpose(image).convert("RGB"), dtype=np.float32) / 255
            return (torch.from_numpy(pixels).unsqueeze(0), job)
        return (InputImpl.VideoFromFile(media), job)


class HiggsfieldImage(HiggsfieldMedia):
    KIND = "image"
    RETURN_TYPES = ("IMAGE", "STRING")
    RETURN_NAMES = ("image", "job_id")


class HiggsfieldVideo(HiggsfieldMedia):
    KIND = "video"
    RETURN_TYPES = ("VIDEO", "STRING")
    RETURN_NAMES = ("video", "job_id")


NODE_CLASS_MAPPINGS = {"PeartoHiggsfieldImage": HiggsfieldImage, "PeartoHiggsfieldVideo": HiggsfieldVideo}
NODE_DISPLAY_NAME_MAPPINGS = {"PeartoHiggsfieldImage": "Higgsfield Image", "PeartoHiggsfieldVideo": "Higgsfield Video"}
