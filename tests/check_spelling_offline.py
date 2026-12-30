import subprocess
import sys
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory

from run_replay import HEADER, ROOT

CASE = "sdk.word_spelling"


def verify(host, worker):
    case, = (line for line in (ROOT / "active.tsv").read_text("utf-8").splitlines()
             if line.startswith(CASE + "\t"))
    with TemporaryDirectory(prefix=".spell-", dir=ROOT.parents[1]) as folder:
        trace = Path(folder) / "network.log"
        command = ["unshare", "--user", "--map-root-user", "--net", "--",
                   "strace", "-f", "-qq", "-e", "trace=%network", "-o", str(trace)]
        subprocess.run([*command, sys.executable, "-B", "-S", "-c",
                        "import socket; socket.socket().close()"], cwd=folder, check=True, timeout=20)
        if "socket(AF_INET," not in trace.read_text("utf-8"):
            raise AssertionError("trace_control")
        trace.unlink()
        result = subprocess.run([*command, host, worker, CASE], cwd=folder,
                                stdout=subprocess.PIPE, encoding="utf-8", check=True, timeout=90)
        if result.stdout != f"{HEADER}\n{case}\tpassed\tcomplete\t0\n":
            raise AssertionError(result.stdout)
        if trace.stat().st_size:
            raise AssertionError(trace.read_text("utf-8"))
    print("case", CASE, "control=socket(AF_INET)", "network_syscalls=0",
          "host_sha256", sha256(host.read_bytes()).hexdigest())


if __name__ == "__main__":
    verify(*(Path(arg).resolve(strict=True) for arg in sys.argv[1:]))
