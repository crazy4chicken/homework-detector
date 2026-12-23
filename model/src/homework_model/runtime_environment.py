"""Automatic runtime-environment capture for candidate inference-cost records.

Capture observes the interpreter and optional runtime that actually loaded the
two real encoder arms. It never imports the optional ML runtime at package
import time, never guesses hardware, and never treats an unavailable device as
usable evidence. Lower-level cost and selection functions still accept explicit
complete environments; only the orchestrator captures at its own boundary.
"""

from __future__ import annotations

import ctypes
import copy
import importlib.metadata
import os
import platform
import re
import subprocess
import sys
from collections.abc import Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from ._canonical import canonical_json, normalized_text_sha256, sha256_hex
from .errors import ValidationError
from .formal_selection import _environment_problem
from .pretrained import PretrainedEncoder

__all__ = [
    "RuntimeEnvironmentCapture",
    "capture_runtime_environment",
]

_CAPTURE_SCHEMA = "homework-model.runtime-environment-capture/1"
_INVENTORY_SCHEMA = "homework-model.captured-distribution-inventory/1"
_CPYTHON_312 = re.compile(r"^3\.12\.\d+$")
_THREAD_ENV = ("OMP_NUM_THREADS", "MKL_NUM_THREADS", "OPENBLAS_NUM_THREADS", "NUMEXPR_NUM_THREADS")
_BLAS_ENV = ("OPENBLAS_NUM_THREADS", "MKL_NUM_THREADS", "BLIS_NUM_THREADS")


def _typed(message: str, code: str = "invalid_runtime_environment_capture") -> ValidationError:
    return ValidationError(message, code=code)


@dataclass(frozen=True, slots=True)
class RuntimeEnvironmentCapture:
    """Validated environment plus separate structural capture evidence.

    ``environment`` is exactly the existing cost-record environment mapping.
    ``evidence`` describes observed sources without being an input to artifact
    identities or the frozen environment digest. It is never committed by
    capture and contains no host name, user name, or filesystem paths.
    """

    environment: dict[str, Any]
    evidence: dict[str, Any]

    def to_dict(self) -> dict[str, Any]:
        return {"environment": copy.deepcopy(self.environment), "evidence": copy.deepcopy(self.evidence)}


def _model_root() -> Path:
    return Path(__file__).resolve().parents[2]


def _uv_lock_bytes(repo_root: str | Path | None) -> bytes:
    root = _model_root() if repo_root is None else Path(repo_root)
    if root.is_dir() and root.name == "model" and (root / "pyproject.toml").is_file():
        lock = root / "uv.lock"
    elif (root / "model").is_dir():
        lock = root / "model" / "uv.lock"
    else:
        lock = root / "uv.lock"
    try:
        return lock.read_bytes()
    except OSError as exc:
        raise _typed("the model uv lockfile is not readable for capture") from exc


def _installed_distributions() -> list[dict[str, str]]:
    """Observed installed distribution inventory independent of install paths."""
    found: list[dict[str, str]] = []
    try:
        distributions = list(importlib.metadata.distributions())
    except Exception as exc:
        raise _typed("installed distribution metadata is not observable") from exc
    for distribution in distributions:
        try:
            name = distribution.metadata.get("Name")
            version = distribution.version
        except Exception as exc:
            raise _typed("installed distribution metadata is incomplete") from exc
        if not isinstance(name, str) or not name.strip() or not isinstance(version, str) or not version.strip():
            raise _typed("installed distribution metadata is incomplete")
        normalized = re.sub(r"[-_.]+", "-", name.strip()).lower()
        found.append({"name": normalized, "version": version.strip()})
    by_name: dict[str, str] = {}
    for entry in found:
        previous = by_name.get(entry["name"])
        if previous is not None and previous != entry["version"]:
            raise _typed("conflicting installed versions for the same distribution")
        by_name[entry["name"]] = entry["version"]
    return [{"name": name, "version": by_name[name]} for name in sorted(by_name)]


def _inventory_digest(inventory: Sequence[dict[str, str]], python_version: str) -> str:
    return sha256_hex(
        canonical_json(
            {
                "schema": _INVENTORY_SCHEMA,
                "python_implementation": "CPython",
                "python_version": python_version,
                "distributions": [dict(item) for item in inventory],
            }
        )
    )


def _sysctl(name: str) -> str:
    try:
        value = subprocess.check_output(
            ["/usr/sbin/sysctl", "-n", name], text=True, timeout=3, stderr=subprocess.DEVNULL
        )
    except (OSError, subprocess.SubprocessError) as exc:
        raise _typed(f"system fact {name} is not observable on this platform") from exc
    if not value.strip():
        raise _typed(f"system fact {name} is not observable on this platform")
    return " ".join(value.split())


def _cpu_model() -> str:
    if sys.platform == "win32":
        try:
            import winreg

            with winreg.OpenKey(
                winreg.HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"
            ) as key:
                value = winreg.QueryValueEx(key, "ProcessorNameString")[0]
            if isinstance(value, str) and value.strip():
                return " ".join(value.split())
        except OSError as exc:
            raise _typed("the CPU model is not observable on this platform") from exc
    elif sys.platform.startswith("linux"):
        try:
            lines = Path("/proc/cpuinfo").read_text(encoding="utf-8", errors="replace").splitlines()
            for line in lines:
                if line.lower().startswith(("model name", "hardware")) and ":" in line:
                    value = " ".join(line.split(":", 1)[1].split())
                    if value:
                        return value
        except OSError as exc:
            raise _typed("the CPU model is not observable on this platform") from exc
    elif sys.platform == "darwin":
        return _sysctl("machdep.cpu.brand_string")
    raise _typed("the CPU model is not observable on this platform")


def _memory_bytes() -> int:
    if sys.platform == "win32":
        from ctypes import wintypes

        class MemoryStatus(ctypes.Structure):
            _fields_ = [
                ("length", wintypes.DWORD),
                ("memory_load", wintypes.DWORD),
                ("total_phys", ctypes.c_ulonglong),
                ("available_phys", ctypes.c_ulonglong),
                ("total_page_file", ctypes.c_ulonglong),
                ("available_page_file", ctypes.c_ulonglong),
                ("total_virtual", ctypes.c_ulonglong),
                ("available_virtual", ctypes.c_ulonglong),
                ("available_extended_virtual", ctypes.c_ulonglong),
            ]

        try:
            kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
            installed = ctypes.c_ulonglong(0)
            kernel32.GetPhysicallyInstalledSystemMemory.argtypes = [ctypes.POINTER(ctypes.c_ulonglong)]
            kernel32.GetPhysicallyInstalledSystemMemory.restype = wintypes.BOOL
            if kernel32.GetPhysicallyInstalledSystemMemory(ctypes.byref(installed)) and installed.value > 0:
                return int(installed.value) * 1024
            status = MemoryStatus()
            status.length = ctypes.sizeof(MemoryStatus)
            kernel32.GlobalMemoryStatusEx.argtypes = [ctypes.POINTER(MemoryStatus)]
            kernel32.GlobalMemoryStatusEx.restype = wintypes.BOOL
            if kernel32.GlobalMemoryStatusEx(ctypes.byref(status)) and status.total_phys > 0:
                return int(status.total_phys)
        except (OSError, AttributeError) as exc:
            raise _typed("physical memory is not observable on this platform") from exc
    elif sys.platform.startswith("linux"):
        try:
            for line in Path("/proc/meminfo").read_text(encoding="utf-8").splitlines():
                if line.startswith("MemTotal:"):
                    return int(line.split()[1]) * 1024
        except (OSError, ValueError, IndexError) as exc:
            raise _typed("physical memory is not observable on this platform") from exc
    elif sys.platform == "darwin":
        try:
            return int(_sysctl("hw.memsize"))
        except ValueError as exc:
            raise _typed("physical memory is not observable on this platform") from exc
    raise _typed("physical memory is not observable on this platform")


def _measured_model_evidence(torch: Any, encoders: Sequence[PretrainedEncoder]) -> str:
    """Read actual loaded parameter dtype/device, not caller-declared metadata."""
    for encoder in encoders:
        model = getattr(encoder, "_model", None)
        parameters = getattr(model, "parameters", None)
        if not callable(parameters):
            raise _typed("loaded encoder model parameters are not inspectable")
        try:
            observed = list(parameters())
        except Exception as exc:
            raise _typed("loaded encoder model parameters are not inspectable") from exc
        if not observed:
            raise _typed("loaded encoder model exposes no parameters")
        for parameter in observed:
            actual_device = getattr(getattr(parameter, "device", None), "type", None)
            if actual_device != encoder.device:
                raise _typed(
                    "loaded encoder parameters are not on the encoder's resolved device",
                    "experiment_device_mismatch",
                )
            if getattr(parameter, "dtype", None) != torch.float32:
                raise _typed("loaded encoder model parameters are not float32")
    return "float32"


def _cuda_driver(torch: Any) -> str:
    """Read a real NVIDIA CUDA driver version; never invent one for another backend."""
    if getattr(getattr(torch, "version", None), "hip", None) is not None:
        raise _typed("ROCm/HIP driver capture is not supported; no driver value is guessed")
    getter = getattr(torch.cuda, "get_driver_version", None)
    if callable(getter):
        try:
            value = getter()
        except Exception as exc:
            raise _typed("the active accelerator driver version is not observable") from exc
        if isinstance(value, int) and not isinstance(value, bool) and value > 0:
            return f"CUDA driver API version {value}"
    try:
        output = subprocess.check_output(
            ["nvidia-smi", "--query-gpu=driver_version", "--format=csv,noheader,nounits"],
            text=True,
            timeout=3,
            stderr=subprocess.DEVNULL,
        )
    except (OSError, subprocess.SubprocessError) as exc:
        raise _typed("the active CUDA driver version is not observable") from exc
    values = {line.strip() for line in output.splitlines() if line.strip()}
    if len(values) != 1:
        raise _typed("the active CUDA driver version is not observable")
    version = next(iter(values))
    if re.fullmatch(r"[0-9]+(?:\.[0-9]+)+", version) is None:
        raise _typed("the active CUDA driver version is not observable")
    return f"NVIDIA driver {version}"


def _observed_accelerator(torch: Any, device: str) -> dict[str, Any]:
    if device == "cpu":
        return {"gpu_model": None, "gpu_count": 0, "accelerator_driver": None}
    if device == "cuda":
        try:
            count = int(torch.cuda.device_count())
            if count < 1 or not bool(torch.cuda.is_available()):
                raise _typed("CUDA was resolved for an encoder but no compatible accelerator is observable")
            names = [str(torch.cuda.get_device_name(index)) for index in range(count)]
        except ValidationError:
            raise
        except Exception as exc:
            raise _typed("CUDA device facts could not be observed") from exc
        names = [" ".join(name.split()) for name in names]
        if not names or any(not name for name in names):
            raise _typed("CUDA device model is not observable")
        return {"gpu_model": " ; ".join(names), "gpu_count": count, "accelerator_driver": _cuda_driver(torch)}
    if device == "mps":
        try:
            available = bool(torch.backends.mps.is_available())
            count = int(torch.mps.device_count())
        except Exception as exc:
            raise _typed("MPS device facts could not be observed") from exc
        if count < 1 or not available:
            raise _typed("MPS was resolved for an encoder but no compatible accelerator is observable")
        version = _sysctl("kern.osproductversion")
        build = _sysctl("kern.osversion")
        return {
            "gpu_model": _metal_gpu_model(),
            "gpu_count": count,
            "accelerator_driver": f"macOS {version} build {build} (Metal/MPS)",
        }
    raise _typed("the encoder's resolved device is not an observable accelerator")


def _metal_gpu_model() -> str:
    """Ask macOS for the display/GPU model instead of inferring it from the CPU."""
    try:
        import json

        output = subprocess.check_output(
            ["/usr/sbin/system_profiler", "SPDisplaysDataType", "-json"],
            text=True,
            timeout=8,
            stderr=subprocess.DEVNULL,
        )
        displays = json.loads(output).get("SPDisplaysDataType")
    except (OSError, subprocess.SubprocessError, ValueError, AttributeError) as exc:
        raise _typed("the Metal GPU model is not observable on this platform") from exc
    if not isinstance(displays, list):
        raise _typed("the Metal GPU model is not observable on this platform")
    names = []
    for entry in displays:
        if not isinstance(entry, dict):
            raise _typed("the Metal GPU model is not observable on this platform")
        value = entry.get("sppci_model")
        if value is not None:
            if not isinstance(value, str) or not value.strip():
                raise _typed("the Metal GPU model is not observable on this platform")
            names.append(" ".join(value.split()))
    if not names:
        raise _typed("the Metal GPU model is not observable on this platform")
    return " ; ".join(names)


def _settings(torch: Any) -> tuple[dict[str, str], dict[str, str]]:
    """Capture actual process runtime thread settings and observable BLAS facts."""
    try:
        aten_threads = int(torch.get_num_threads())
        interop_threads = int(torch.get_num_interop_threads())
        info = torch.__config__.parallel_info()
    except Exception as exc:
        raise _typed("runtime thread and library configuration is not observable") from exc
    if aten_threads <= 0 or interop_threads <= 0 or not isinstance(info, str) or not info.strip():
        raise _typed("runtime thread and library configuration is not observable")
    thread_settings: dict[str, str] = {
        "torch_intraop_threads": str(aten_threads),
        "torch_interop_threads": str(interop_threads),
    }
    for name in _THREAD_ENV:
        value = os.environ.get(name)
        if value is not None and value.strip():
            thread_settings[name] = value.strip()
    backends = torch.backends
    try:
        mkl_available = bool(backends.mkl.is_available())
        onednn_available = bool(backends.mkldnn.is_available())
    except Exception as exc:
        raise _typed("active BLAS or oneDNN backend availability is not observable") from exc
    blas_settings: dict[str, str] = {
        "mkl_available": str(mkl_available),
        "onednn_available": str(onednn_available),
    }
    for name in _BLAS_ENV:
        value = os.environ.get(name)
        if value is not None and value.strip():
            blas_settings[name] = value.strip()
    if mkl_available:
        match = re.search(r"(?:MKL|Math Kernel Library) Version ([0-9][^\r\n]*?) for ", info)
        if match is None:
            raise _typed("the active MKL version is not observable")
        blas_settings["mkl_version"] = " ".join(match.group(1).split())
    if onednn_available:
        match = re.search(r"MKL-DNN v([0-9][^\s]*)", info)
        if match is not None:
            blas_settings["onednn_version"] = match.group(1)
    capability = getattr(getattr(backends, "cpu", None), "get_cpu_capability", None)
    if callable(capability):
        try:
            value = capability()
        except Exception as exc:
            raise _typed("CPU capability could not be observed") from exc
        if isinstance(value, str) and value.strip():
            blas_settings["cpu_capability"] = value.strip()
    return thread_settings, blas_settings


def capture_runtime_environment(
    run: Any,
    *,
    repo_root: str | Path | None = None,
    concurrent_workload_confirmed: bool,
) -> RuntimeEnvironmentCapture:
    """Capture complete cost-record environment provenance for a real run.

    The caller must explicitly confirm that no other workload is using the
    measured machine for the duration of the measurement. That confirmation is
    recorded as an acknowledgement; capture cannot prove global machine
    exclusivity by itself. Only actual offline pretrained/LoRA encoders with a
    concrete resolved device and float32 parameters are accepted. Observed
    facts come from this interpreter and its already-loaded runtime; this
    function imports no optional runtime, launches no inference, reads no
    validation scores, writes no files, and does not measure latency. Package
    import remains dependency-free; torch is imported only after real encoder
    arms are established, and its absence is a typed capture failure.
    """
    from .experiments import CandidateExperimentRun, FROZEN_BASE_CANDIDATE_ID, LORA_CANDIDATE_ID

    if not isinstance(run, CandidateExperimentRun):
        raise _typed("run must be a CandidateExperimentRun")
    if not isinstance(concurrent_workload_confirmed, bool):
        raise _typed("concurrent_workload_confirmed must be an explicit boolean acknowledgement")
    if concurrent_workload_confirmed is not True:
        raise _typed(
            "no-concurrent-workload confirmation is required before capturing cost environment",
            "runtime_environment_concurrency_unconfirmed",
        )
    expected_arms = (FROZEN_BASE_CANDIDATE_ID, LORA_CANDIDATE_ID)
    if tuple(getattr(arm, "candidate_id", None) for arm in run.arms) != expected_arms:
        raise _typed("run does not contain the frozen-base and LoRA candidate arms in order")
    encoders: list[PretrainedEncoder] = []
    for arm in run.arms:
        encoder = arm.encoder
        if not isinstance(encoder, PretrainedEncoder):
            raise _typed("automatic capture requires actual loaded pretrained encoders, not synthetic doubles")
        device = getattr(encoder, "device", None)
        if device not in ("cpu", "cuda", "mps") or not isinstance(device, str):
            raise _typed("loaded encoder does not expose a concrete resolved device")
        encoders.append(encoder)
    if not encoders or len({encoder.device for encoder in encoders}) != 1:
        raise _typed("loaded candidate encoders are not on one matching resolved device", "experiment_device_mismatch")
    device = encoders[0].device
    if sys.implementation.name != "cpython" or _CPYTHON_312.fullmatch(platform.python_version()) is None:
        raise _typed("runtime capture requires observed CPython 3.12", "unsupported_runtime_environment")
    try:
        os_name = platform.platform()
        if not isinstance(os_name, str) or not os_name.strip():
            raise _typed("the operating system is not observable")
        os_name = os_name.strip()
        if platform.machine() not in ("AMD64", "ARM64", "aarch64", "arm64", "x86_64"):
            raise _typed("the machine architecture is not supported")
        count = os.cpu_count()
        if not isinstance(count, int) or isinstance(count, bool) or count <= 0:
            raise _typed("logical CPU count is not observable")
        model_name = _cpu_model()
        if not isinstance(model_name, str) or not model_name.strip():
            raise _typed("the CPU model is not observable")
        memory = _memory_bytes()
        if not isinstance(memory, int) or isinstance(memory, bool) or memory <= 0:
            raise _typed("physical memory is not observable")
    except ValidationError:
        raise
    except Exception as exc:
        raise _typed("OS or CPU facts could not be observed") from exc
    try:
        import torch
    except Exception as exc:
        raise ValidationError(
            "pretrained runtime is unavailable for environment capture",
            code="runtime_environment_torch_unavailable",
        ) from exc
    try:
        if device == "cpu":
            available = True
        elif device == "cuda":
            available = bool(torch.cuda.is_available())
        else:
            available = bool(torch.backends.mps.is_available())
    except Exception as exc:
        raise _typed("the encoders' resolved runtime device availability is not observable") from exc
    if not available:
        raise _typed("the encoders' resolved accelerator is not available to the capturing runtime")
    accelerator = _observed_accelerator(torch, device)
    threads, blas = _settings(torch)
    precision = _measured_model_evidence(torch, encoders)
    uv_digest = normalized_text_sha256(_uv_lock_bytes(repo_root))
    distribution_inventory = _installed_distributions()
    environment_lock = _inventory_digest(distribution_inventory, platform.python_version())
    environment: dict[str, Any] = {
        "python_implementation": "CPython",
        "python_version": platform.python_version(),
        "os": os_name,
        "cpu_model": model_name,
        "cpu_count": count,
        "memory_bytes": memory,
        "gpu_model": accelerator["gpu_model"],
        "gpu_count": accelerator["gpu_count"],
        "accelerator_device": device,
        "accelerator_driver": accelerator["accelerator_driver"],
        "precision": precision,
        "thread_settings": threads,
        "blas_settings": blas,
        "uv_lock_sha256": uv_digest,
        "environment_lock_sha256": environment_lock,
        "concurrent_workload": False,
    }
    problem = _environment_problem(environment)
    if problem is not None:
        raise _typed(problem)
    evidence: dict[str, Any] = {
        "schema": _CAPTURE_SCHEMA,
        "capture_kind": "runtime_observation_with_explicit_caller_concurrency_acknowledgement",
        "encoder_devices": [encoder.device for encoder in encoders],
        "measured_precision": precision,
        "concurrent_workload_confirmed_by_caller": True,
        "concurrent_workload_independently_probed": False,
        "distribution_inventory": distribution_inventory,
        "environment_digest_sha256": sha256_hex(canonical_json(environment)),
        "runtime_versions_observed": {
            name: next((item["version"] for item in distribution_inventory if item["name"] == name), None)
            for name in ("torch", "transformers", "peft", "accelerate", "safetensors")
        },
        "not_included_in_artifact_identities_or_hashes": True,
    }
    return RuntimeEnvironmentCapture(environment=environment, evidence=evidence)
