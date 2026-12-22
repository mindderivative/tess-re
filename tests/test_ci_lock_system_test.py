"""`tools/ci_lock_system_test.py`: the pure parts (the guards that keep it off a workstation, the parsers).

The script itself installs files as root and creates an account: it runs only in the CI container (the
Rust and Python jobs of `ci.yml`), never here. What matters in these tests is that it refuses to start
whenever any one guard is missing, and that importing it does nothing.
"""

from __future__ import annotations

import importlib.util
import stat
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("ci_lock_system_test", ROOT / "tools" / "ci_lock_system_test.py")
assert spec is not None and spec.loader is not None
system_test = importlib.util.module_from_spec(spec)
sys.modules["ci_lock_system_test"] = system_test  # dataclasses look the module up by name
spec.loader.exec_module(system_test)

OVERLAY_MOUNTS = (
    "700 600 0:60 / / rw,relatime - overlay overlay rw,lowerdir=/x\n"
    "701 700 0:61 / /proc rw,nosuid - proc proc rw\n"
    "702 700 0:62 /etc/hosts /etc/hosts ro - tmpfs tmpfs rw\n"
    "703 700 0:63 /resolv.conf /etc/resolv.conf ro - tmpfs tmpfs rw\n"
    "704 700 0:64 / /cache rw - btrfs /dev/sda rw\n"
)

CONTAINER = dict(
    env={
        "TESS_RE_CI_SYSTEM": "1",
        "CI": "true",
        "GITHUB_ACTIONS": "true",
        "GITHUB_WORKSPACE": str(ROOT),
    },
    euid=0,
    containerenv=True,
    dockerenv=False,
    hostname="3f2a9c1d7b44",
    cgroup_text="0::/\n",
    pid1_comm="sleep\n",
    pid1_environ="PATH=/usr/bin\0container=podman\0",
    existing=[],
    account_exists=False,
    uid_map_text="         0       1000          1\n         1     524288      65536\n",
    mountinfo_text=OVERLAY_MOUNTS,
    toolbox_marker=False,
    root=str(ROOT),
)


def problems(**changes: object) -> list[str]:
    return system_test.guard_problems(**{**CONTAINER, **changes})


def env_without(*names: str) -> dict[str, str]:
    return {k: v for k, v in CONTAINER["env"].items() if k not in names}


def test_a_fresh_ci_container_passes_every_guard():
    assert problems() == []


@pytest.mark.parametrize(
    ("change", "word"),
    [
        ({"env": env_without("TESS_RE_CI_SYSTEM")}, "TESS_RE_CI_SYSTEM"),
        ({"env": {**CONTAINER["env"], "TESS_RE_CI_SYSTEM": "yes"}}, "TESS_RE_CI_SYSTEM"),
        ({"env": env_without("CI")}, "CI=true"),
        ({"env": env_without("GITHUB_ACTIONS")}, "GITHUB_ACTIONS"),
        ({"env": env_without("GITHUB_WORKSPACE")}, "GITHUB_WORKSPACE is not set"),
        ({"env": {**CONTAINER["env"], "GITHUB_WORKSPACE": "/somewhere/else"}}, "not inside GITHUB_WORKSPACE"),
        ({"euid": 1000}, "not root"),
        ({"containerenv": False, "dockerenv": False}, "not a container"),
        ({"hostname": "phil-desktop", "cgroup_text": "0::/user.slice/session-2.scope\n", "pid1_comm": "systemd\n", "pid1_environ": ""}, "fewer than two"),
        ({"hostname": "phil-desktop", "cgroup_text": "0::/\n", "pid1_comm": "systemd\n", "pid1_environ": "container=podman\0"}, "fewer than two"),
        ({"uid_map_text": "         0          0 4294967295\n"}, "uid 0 to host uid 0"),
        ({"uid_map_text": ""}, "unreadable"),
        ({"toolbox_marker": True}, "toolbox"),
        ({"env": {**CONTAINER["env"], "DISTROBOX_ENTER_PATH": "/usr/bin/x"}}, "DISTROBOX_ENTER_PATH"),
        ({"env": {**CONTAINER["env"], "TOOLBOX_PATH": "/usr/bin/toolbox"}}, "TOOLBOX_PATH"),
        ({"mountinfo_text": "22 1 8:2 / / rw - ext4 /dev/sda2 rw\n"}, "not an overlay"),
        ({"mountinfo_text": OVERLAY_MOUNTS + "705 700 0:65 / /etc rw - ext4 /dev/sda rw\n"}, "/etc is a mount point"),
        ({"mountinfo_text": OVERLAY_MOUNTS + "705 700 0:65 / /var/lib rw - ext4 /dev/sda rw\n"}, "/var/lib is a mount point"),
        ({"mountinfo_text": OVERLAY_MOUNTS + "705 700 0:65 / /usr/lib/tess-lock rw - ext4 /dev/sda rw\n"}, "/usr/lib/tess-lock is a mount point"),
        ({"existing": ["/etc/pam.d/tess-lock"]}, "/etc/pam.d/tess-lock already exists"),
        ({"existing": ["/etc/pam.d/tess-lock.bak-20260101-000000"]}, "tess-lock.bak-20260101-000000 already exists"),
        ({"existing": ["/usr/lib/tess-lock"]}, "/usr/lib/tess-lock already exists"),
        ({"existing": ["/var/lib/tess-lock"]}, "/var/lib/tess-lock already exists"),
        ({"account_exists": True}, "already exists"),
    ],
)
def test_each_missing_guard_alone_refuses(change, word):
    found = problems(**change)
    assert found, change
    assert any(word in line for line in found), found


def test_a_workstation_trips_every_guard_at_once_and_all_are_reported():
    found = problems(
        env={"DISTROBOX_X": "1"},
        euid=1000,
        containerenv=False,
        dockerenv=False,
        hostname="phil-desktop",
        cgroup_text="0::/init.scope\n",
        pid1_comm="systemd\n",
        pid1_environ="",
        existing=["/etc/pam.d/tess-lock", "/usr/lib/tess-lock", "/var/lib/tess-lock"],
        account_exists=True,
        uid_map_text="         0          0 4294967295\n",
        mountinfo_text="22 1 8:2 / / rw - ext4 /dev/sda2 rw\n23 22 8:3 / /var/lib rw - ext4 /dev/sda3 rw\n",
        toolbox_marker=True,
    )
    assert len(found) == 16, found


def test_podmans_single_file_mounts_are_fine_but_a_mount_above_the_install_is_not():
    paths = ["/etc/pam.d/tess-lock", "/usr/lib/tess-lock", "/var/lib/tess-lock"]
    assert system_test.mount_guard_problems(OVERLAY_MOUNTS, paths) == []
    assert system_test.mount_guard_problems(OVERLAY_MOUNTS.replace(" overlay overlay", " fuse.overlayfs fuse"), paths) == []
    assert system_test.mount_guard_problems("", paths) == ["/proc/self/mountinfo has no mount for /"]


def test_the_ci_environment_needs_the_repo_inside_the_workspace(tmp_path):
    workspace = tmp_path / "work"
    (workspace / "repo").mkdir(parents=True)
    env = {"CI": "true", "FORGEJO_ACTIONS": "true", "GITHUB_WORKSPACE": str(workspace)}
    assert system_test.ci_env_problems(env, str(workspace / "repo")) == []
    assert system_test.ci_env_problems(env, str(workspace)) == []
    assert system_test.ci_env_problems(env, str(tmp_path / "workmore")) != []
    assert system_test.ci_env_problems({**env, "CI": "1"}, str(workspace)) != []
    assert system_test.ci_env_problems({**env, "FORGEJO_ACTIONS": "false"}, str(workspace)) != []


def test_the_uid_map_must_not_be_the_identity_map():
    assert system_test.uid_map_problems("         0       1000          1\n         1     524288      65536\n") == []
    assert system_test.uid_map_problems("         0          0 4294967295\n")
    assert system_test.uid_map_problems("         0          0          1\n         1     524288      65536\n")
    assert system_test.uid_map_problems("garbage")


@pytest.mark.parametrize(
    ("hostname", "cgroup", "pid1", "environ", "expected"),
    [
        ("desktop", "0::/init.scope", "systemd", "", False),
        ("desktop", "0::/", "init", "", False),
        ("desktop", "", "", "", False),
        ("desktop", "0::/machine.slice/libpod-abc.scope", "systemd", "", False),  # one hint is not enough
        ("desktop", "0::/", "sleep", "", False),
        ("3f2a9c1d7b44", "0::/", "systemd", "", False),
        ("desktop", "0::/", "systemd", "container=podman\0", False),
        ("3f2a9c1d7b44", "0::/", "sleep", "", True),
        ("desktop", "0::/libpod-abc", "sleep", "", True),
        ("desktop", "0::/", "sleep", "PATH=/bin\0container=podman\0", True),
        ("desktop", "12:memory:/docker/abc", "systemd", "container=oci\0", True),
    ],
)
def test_a_container_needs_two_independent_hints(hostname, cgroup, pid1, environ, expected):
    assert system_test.looks_like_container(hostname, cgroup, pid1, environ) is expected


def test_main_refuses_without_the_guards_and_touches_nothing():
    assert system_test.main(["--helper", "/nonexistent"], {}) == 2


def test_the_phases_need_install_and_template_needs_a_python():
    assert system_test.parse_args([]).phases == ["install", "negative", "hostile", "kill", "pam"]
    assert system_test.parse_args(["--phases", "kill"]).phases == ["install", "kill"]
    with pytest.raises(SystemExit):
        system_test.parse_args(["--phases", "template"])
    with pytest.raises(SystemExit):
        system_test.parse_args(["--phases", "nonsense"])
    assert system_test.parse_args(["--phases", "template", "--python", "py"]).phases == ["install", "template"]


def test_mount_options_come_from_the_longest_matching_mount_point():
    text = (
        "22 1 0:21 / / rw,relatime - overlay overlay rw\n"
        "30 22 0:25 / /usr rw,nosuid,relatime - ext4 /dev/sda rw\n"
        "31 22 0:26 / /usr/sbin rw,relatime - ext4 /dev/sdb rw\n"
        "32 22 0:27 / /usrx ro,nosuid - tmpfs tmpfs rw\n"
    )
    assert system_test.mount_options_for("/usr/sbin/unix_chkpwd", text) == frozenset({"rw", "relatime"})
    assert "nosuid" in system_test.mount_options_for("/usr/bin/x", text)
    assert system_test.mount_options_for("/etc/pam.d", text) == frozenset({"rw", "relatime"})
    assert system_test.mount_options_for("/etc", "") is None


def test_unix_chkpwd_problems():
    ok = dict(mode=0o102755 | stat.S_IFREG, gid=42, uid=0, overflow_uid=65534, overflow_gid=65534, options=frozenset({"rw"}))
    assert system_test.chkpwd_problems(**ok) == []
    assert system_test.chkpwd_problems(**{**ok, "mode": 0o100755}) != []
    assert any("not mapped" in line for line in system_test.chkpwd_problems(**{**ok, "gid": 65534}))
    assert any("nosuid" in line for line in system_test.chkpwd_problems(**{**ok, "options": frozenset({"nosuid"})}))
    assert system_test.chkpwd_problems(**{**ok, "mode": 0o104755 | stat.S_IFREG, "uid": 0}) == []


def test_faillock_output_counts_only_valid_failures():
    text = (
        "tesslocksys:\n"
        "When                Type  Source                                           Valid\n"
        "2026-12-21 10:00:00 TTY                                                      V\n"
        "2026-12-21 10:00:03 RHOST 192.0.2.1                                          V\n"
        "2026-12-21 10:00:09 TTY   /dev/pts/0                                         I\n"
    )
    assert system_test.count_valid_failures(text) == 2
    assert system_test.count_valid_failures("tesslocksys:\nWhen Type Source Valid\n") == 0
    assert system_test.count_valid_failures("") == 0


TODAYS_COUNTS = {"install": 22, "negative": 17, "template": 9, "hostile": 14, "kill": 9, "pam": 26}  # the real CI runs


def test_every_phase_has_a_floor_below_what_a_real_run_gives():
    assert set(system_test.PHASE_FLOORS) == set(system_test.PHASES) == set(TODAYS_COUNTS)
    for name, floor in system_test.PHASE_FLOORS.items():
        assert 0 < floor < TODAYS_COUNTS[name], name
    # the sums the real runs reported (88 for the default phases, 31 for install + template) stay above the floors
    assert sum(TODAYS_COUNTS[n] for n in system_test.DEFAULT_PHASES) == 88
    assert TODAYS_COUNTS["install"] + TODAYS_COUNTS["template"] == 31


def test_a_full_run_meets_the_floors_and_a_degraded_phase_does_not():
    assert system_test.floor_problems(TODAYS_COUNTS, system_test.PHASES) == []
    # kill with no failure-delay window to kill in (8, one check skipped) is still a pass
    assert system_test.floor_problems({**TODAYS_COUNTS, "kill": 8}, system_test.PHASES) == []
    floors = system_test.PHASE_FLOORS
    assert system_test.floor_problems({**TODAYS_COUNTS, "pam": floors["pam"] - 1}, system_test.PHASES) == [
        f"phase pam: {floors['pam'] - 1} assertions passed, the floor is {floors['pam']}"
    ]
    exactly = {name: floors[name] for name in system_test.PHASES}
    assert system_test.floor_problems(exactly, system_test.PHASES) == []


def test_a_phase_that_never_ran_is_below_its_floor_and_an_unrequested_one_is_not_checked():
    found = system_test.floor_problems({"install": 22}, ["install", "kill"])
    assert len(found) == 1 and found[0].startswith("phase kill: 0 assertions passed")
    assert system_test.floor_problems({"install": 22}, ["install"]) == []
    assert system_test.floor_problems({}, []) == []
