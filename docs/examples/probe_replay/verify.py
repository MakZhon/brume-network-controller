"""Independent expectations for the compiled local replay CLI. Python 3.10+."""
import json
from copy import deepcopy
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
if len(sys.argv) != 2:
    sys.exit("Usage: python3 verify.py PATH_TO_PROBE_REPLAY")
exe = Path(sys.argv[1]).resolve()
runs = 0

def check(ok, why):
    if not ok:
        raise AssertionError(f"case {runs}: {why}")

def run(obj, reject=False):
    global runs
    runs += 1
    raw = obj if isinstance(obj, bytes) else json.dumps(obj).encode()
    proc = subprocess.run([exe], input=raw, capture_output=True, timeout=5)
    if reject:
        check(proc.returncode == 1 and not proc.stdout, "expected clean rejection")
        check(b"PRIVATE" not in proc.stderr and proc.stderr.startswith(b"probe_replay:"), "diagnostic")
        return None
    check(proc.returncode == 0 and not proc.stderr, "expected acceptance")
    out = json.loads(proc.stdout)
    check(out["tested"] is False and out["dataset"] == "demo", "evidence labels")
    return out

a, b = (json.loads((HERE / f"{name}.json").read_text()) for name in ("home", "control"))
for obj, states in [(a, ["observed","timeout","timeout","observed","reset","unknown","unknown"]),
                    (b, ["observed"]*5+["unknown"]*2)]:
    out = run(obj)
    check([r["result"]["status"] for r in out["rows"]] == states, "observed / failed / unknown")
    check(out["summary"]["remote_ips"] == 6, "IP is not a flow ID")
    check(run(obj) == out, "determinism")
    for r in out["rows"]:
        check(r["bytes_out"] + r["bytes_in"] == sum(e["bytes"] for e in r["flow"]["events"]), "bytes")

for idx, kinds, expected in [
    (0,["dns_query","dns_error"],"dns_error"),
    (0,["dns_query"],"timeout"),
    (1,["syn","syn_ack"],"unknown"),
    (1,["syn","syn_ack","ack_out"],"unknown"),
    (1,["client_hello","ack_in"],"timeout"),
    (1,["client_hello","server_hello"],"observed"),
    (1,["client_hello","data_in"],"unknown"),
    (1,["client_hello","reset_out"],"reset"),
    (2,["udp_out","icmp_error"],"unreachable"),
    (2,["udp_out","udp_in"],"observed"),
    (3,["data_in"],"unknown"),
    (3,["data_out","ack_in"],"timeout"),
    (3,["data_out","ack_in","data_in"],"observed"),
    (4,["syn","syn_ack","ack_out"],"observed"),
    (4,["syn","reset_in"],"reset"),
]:
    item = deepcopy(a)
    f = item["flows"][idx]
    f["events"] = [dict(ms=20+i*7,kind=k,bytes=75) for i,k in enumerate(kinds)]
    for complete in (True,False):
        f["complete"]=complete
        r=run(item)["rows"][idx]["result"]
        check(r["status"] == (expected if complete else "unknown"), kinds)

for ms in [0,1,3499,3500,3501,4999,5000]:
    item=deepcopy(a)
    item["flows"][2]["events"]=[dict(ms=ms,kind="udp_out",bytes=76)]
    r=run(item)["rows"][2]["result"]
    check(r["status"]==("timeout" if ms<=3500 else "unknown"), ms)

for key, val in [("client","192.168.8.99"),("remote","2001:db8::7"),("remote_port",65536),
                 ("transport","tcp"),("events",[]),("id",2),("complete",None),
                 ("goal","connect"),("domain","PRIVATE/path"),("domain","x..example")]:
    item=deepcopy(a)
    item["flows"][0][key]=val
    run(item,True)
for key,val in [("schema",2),("dataset","PRIVATE"),("wait_ms",0),("clients",[]),
                ("clients",a["clients"]*2),("window_ms",200),("window_ms",120001)]:
    run({**a,key:val},True)
raw=json.dumps(a).encode()
run(raw.ljust(524288))
for bad in [raw.ljust(524289), b'null', b'{}{}', raw.replace(b'"kind":',b'"k\\u0069nd":"PRIVATE","kind":',1),
            raw.replace(b'"ms": 5,',b'"ms": 20,',1),raw.replace(b'"bytes": 60',b'"bytes": 0',1)]:
    run(bad,True)
print(f"OK: {runs} offline CLI checks")
