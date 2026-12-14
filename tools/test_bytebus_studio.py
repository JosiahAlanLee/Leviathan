import copy
import json
from pathlib import Path
import socket
import subprocess
import sys
import time
import tempfile
import unittest
from unittest.mock import patch
from bytebus_lan import Frame
from bytebus_control import Health, UNKNOWN32, UNKNOWN64
from bytebus_studio import Studio, validate, atomic_json, load, host_pressure, run

def fixture():
    return dict(version=1, revision=1, name="Test", bind="127.0.0.1:9488",
                nodes=[dict(id=i, name=f"Node {i}", endpoint=f"127.0.0.1:{9488+i}",tx=i,rx=100+i) for i in range(1,4)],
                routes=[dict(source=1,destination=2,operation="identity",mask=255)])

class StudioTest(unittest.TestCase):
    def test_kernel_pressure_unavailable_and_valid(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            self.assertEqual(host_pressure(root),dict(cpu=None,memory=None,io=None))
            (root/"cpu").write_text("some avg10=2.34 avg60=1.01 avg300=0.20 total=8\n")
            (root/"memory").write_text("some avg10=nan avg60=0.00\n")
            (root/"io").write_text("bad data\n")
            self.assertEqual(host_pressure(root),dict(cpu=2.34,memory=None,io=None))

    def test_health_probe_is_legacy_size_session_bound_and_rate_limited(self):
        class Sink:
            def __init__(self): self.sent=[]
            def sendto(self,raw,addr): self.sent.append((raw,addr))
        s=Studio(fixture(),1.)
        sender=("127.0.0.1",9489)
        sink=Sink()
        s.tick(sink,1.)
        self.assertFalse(any(raw[:4]==b"BBQ1" for raw,_ in sink.sent))
        s.ingest(Frame(0,1,10,1,0,0).pack(),sender,1.)
        sink.sent.clear()
        s.tick(sink,1.1)
        probes=[(raw,addr) for raw,addr in sink.sent if raw[:4]==b"BBQ1"]
        self.assertEqual(len(probes),1)
        raw,addr=probes[0]
        self.assertEqual(addr,sender)
        self.assertEqual(len(raw),40)
        self.assertEqual(raw[4:8],b"\0\0\x01\0")
        self.assertEqual(int.from_bytes(raw[8:16],"little"),10)
        self.assertEqual(raw[16:],bytes(24))
        with self.assertRaises(ValueError):Frame.unpack(raw)
        sink.sent.clear()
        s.tick(sink,1.2)
        self.assertFalse(any(raw[:4]==b"BBQ1" for raw,_ in sink.sent))
        s.tick(sink,2.2)
        self.assertFalse(any(raw[:4]==b"BBQ1" for raw,_ in sink.sent)) # expired

    def test_health_wire_and_independent_lease(self):
        s=Studio(fixture(),1.)
        sender=("127.0.0.1",9489)
        f=Health(1,3,1,10,1,1000,4,UNKNOWN64,UNKNOWN64,UNKNOWN32,UNKNOWN32)
        raw=f.pack()
        self.assertEqual(len(raw),64)
        self.assertEqual(raw[:8],b"BBC1\x01\x03\x01\x00")
        self.assertEqual(raw[40:],b"\xff"*24)
        self.assertEqual(Health.unpack(raw),f)
        for invalid in (raw[:-1],raw+b"\0",raw[:5]+b"\x80"+raw[6:]):
            with self.assertRaises(ValueError):Health.unpack(invalid)
        s.ingest(raw,sender,1.)
        self.assertIsNone(s.status(1.)["nodes"][0]["health"])
        s.ingest(Frame(0,1,10,1,0,0).pack(),sender,1.)
        s.ingest(raw,("127.0.0.1",9491),1.1)
        self.assertIsNone(s.status(1.1)["nodes"][0]["health"])
        s.ingest(raw,sender,1.1)
        h=s.status(1.1)["nodes"][0]["health"]
        self.assertTrue(h["online"]);self.assertTrue(h["remote_valid"])
        self.assertIsNone(h["callbacks"]);self.assertEqual(h["received"],4)
        self.assertEqual(s.word(2,1.1),0)
        s.ingest(raw,sender,1.6)
        self.assertAlmostEqual(s.status(1.6)["nodes"][0]["health"]["age_ms"],500,delta=1)
        self.assertIsNone(s.word(2,1.8)) # health never renews musical state
        self.assertFalse(s.status(4.2)["nodes"][0]["health"]["online"])
        s.ingest(Frame(1,1,11,1,0,0).pack(),sender,4.3)
        self.assertIsNone(s.status(4.3)["nodes"][0]["health"])
        s.ingest(raw,sender,4.4) # retired session
        self.assertIsNone(s.status(4.4)["nodes"][0]["health"])
        f2=Health(3,1,1,11,1,2000,7,123,2,1,900)
        s.ingest(f2.pack(),sender,4.4)
        h=s.status(4.4)["nodes"][0]["health"]
        self.assertEqual((h["client"],h["callbacks"],h["deadline_misses"],h["xruns"],h["load_p99_permille"]),("Leviathan Droid",123,2,1,900))
        self.assertEqual(s.word(2,4.4),1)

    def test_startup_save_is_applied_on_first_poll(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "session.json"
            status = Path(tmp) / "status.json"
            data = fixture()
            atomic_json(path, data)
            original_init = Studio.__init__

            def save_after_init(studio, initial, now):
                original_init(studio, initial, now)
                data["revision"] = 2
                atomic_json(path, data)

            # Simulate an editor save after validation but before the socket opens.
            with patch.object(Studio, "__init__", save_after_init), patch("socket.socket") as sock:
                sock.return_value.__enter__.return_value.recvfrom.side_effect = KeyboardInterrupt
                run(path, status)
            self.assertEqual(load(status)["revision"], 2)

    def test_validation(self):
        for change in (lambda d:d.update(bind=None),
                       lambda d:d["nodes"][0].update(endpoint=123),
                       lambda d:d["routes"].append(dict(d["routes"][0])),
                       lambda d:d["routes"][0].update(source=2),
                       lambda d:d["nodes"][1].update(endpoint=d["nodes"][0]["endpoint"]),
                       lambda d:d["nodes"][0].update(endpoint="8.8.8.8:9489"),
                       lambda d:d["routes"][0].update(mask=256)):
            d=fixture()
            change(d)
            with self.assertRaises(ValueError):
                validate(d)
    def test_stable_destination_and_repatch(self):
        d=fixture()
        s=Studio(d, 1.)
        s.ingest(Frame(0,1,10,1,0,0).pack(), ("127.0.0.1",9489),1.)
        self.assertEqual(s.word(2,1.1),0)
        old=s.outputs[2].frame(0,1.1)
        s.ingest(Frame(165,3,30,1,0,0).pack(), ("127.0.0.1",9491),1.1)
        d["revision"]=2
        d["routes"][0].update(source=3, operation="invert")
        s.apply(d,1.2)
        new=s.outputs[2].frame(s.word(2,1.2),1.2)
        self.assertEqual((new.word,new.stream,new.session,new.seq),(90,102,old.session,old.seq+1))
        self.assertIsNone(s.word(2,1.9))
        # Invalid replacement never changes the live graph.
        bad=copy.deepcopy(d);bad["routes"][0]["source"]=2
        with self.assertRaises(ValueError):s.apply(bad,2)
        self.assertEqual(s.writers[2]["source"],3)
    def test_wrong_source_and_duplicates(self):
        s=Studio(fixture(),1)
        wire=Frame(1,1,10,1,0,0).pack()
        s.ingest(wire,("127.0.0.1",9491),1)
        self.assertIsNone(s.word(2,1))
        s.ingest(wire,("127.0.0.1",9489),1)
        s.ingest(wire,("127.0.0.1",9489),1.6)
        self.assertIsNone(s.word(2,1.8))
        s.ingest(Frame(2,1,10,4,0,2).pack(),("127.0.0.1",9489),2)
        self.assertEqual(s.status(2)["nodes"][0]["gaps"],2)
    def test_udp_outputs(self):
        with socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as out, socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as dst:
            out.bind(("127.0.0.1",0));dst.bind(("127.0.0.1",0));dst.settimeout(1)
            d=fixture();d["bind"]="127.0.0.1:"+str(out.getsockname()[1])
            d["nodes"][1]["endpoint"]="127.0.0.1:"+str(dst.getsockname()[1])
            s=Studio(d,1)
            s.ingest(Frame(0,1,1,1,0,0).pack(),("127.0.0.1",9489),1)
            s.tick(out,1.1)
            raw,src=dst.recvfrom(41)
            self.assertEqual(src,out.getsockname())
            self.assertEqual((Frame.unpack(raw).stream,Frame.unpack(raw).word),(102,0))
    def test_live_relay_repatch(self):
        # Real independent process, three bound peers, stable destination stream.
        # No timing assertions tighter than the protocol's lease.
        with tempfile.TemporaryDirectory() as tmp, \
             socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as a, \
             socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as b, \
             socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as c:
            for peer in (a,b,c):
                peer.bind(("127.0.0.1",0))
                peer.settimeout(.05)
            with socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as probe:
                probe.bind(("127.0.0.1",0))
                addr=probe.getsockname()
            d=fixture()
            d["bind"]=f"{addr[0]}:{addr[1]}"
            for node,peer in zip(d["nodes"],(a,b,c)):
                host,port=peer.getsockname()
                node["endpoint"]=f"{host}:{port}"
            session=Path(tmp)/"studio.json"
            status=Path(str(session)+".status.json")
            atomic_json(session,d)
            script=Path(__file__).resolve().with_name("bytebus_studio.py")
            process=subprocess.Popen([sys.executable,str(script),str(session)],
                                     stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
            sequence=0
            def pump(wanted,revision,expect_error=False):
                nonlocal sequence
                deadline=time.monotonic()+5
                while time.monotonic()<deadline:
                    self.assertIsNone(process.poll(),"Relay process exited")
                    sequence+=1
                    a.sendto(Frame(0,1,101,sequence,0,sequence).pack(),addr)
                    a.sendto(Health(1,1,1,101,sequence,sequence,0,UNKNOWN64,UNKNOWN64,UNKNOWN32,UNKNOWN32).pack(),addr)
                    c.sendto(Frame(165,3,303,sequence,0,sequence).pack(),addr)
                    try:
                        wire,origin=b.recvfrom(41)
                        frame=Frame.unpack(wire)
                    except socket.timeout:
                        continue
                    if origin!=addr or frame.stream!=102 or frame.word!=wanted:
                        continue
                    try:
                        state=load(status)
                    except (OSError,ValueError):
                        continue
                    if state["revision"]==revision and bool(state["error"])==expect_error and state["nodes"][0]["health"] is not None:
                        return frame
                self.fail(f"Relay did not produce expected word {wanted}, revision {revision}")
            try:
                first=pump(0,1)
                d["revision"]=2
                d["routes"][0].update(source=3,operation="invert")
                atomic_json(session,d)
                second=pump(90,2)
                self.assertEqual(first.session,second.session)
                self.assertGreater(second.seq,first.seq)
                invalid=copy.deepcopy(d)
                invalid["revision"]=3
                invalid["nodes"][0]["endpoint"]=None
                atomic_json(session,invalid)
                third=pump(90,2,True)
                self.assertEqual(third.session,second.session)
                # Recover before testing a decoder failure so stale errors
                # cannot satisfy the next pump.
                atomic_json(session,d)
                pump(90,2)
                session.write_bytes(b"[" * 5000 + b"]" * 5000)
                self.assertEqual(pump(90,2,True).session, first.session)
                d["revision"]=4
                d["routes"]=[]
                atomic_json(session,d)
                fourth=pump(None,4)
                self.assertEqual(fourth.session,first.session)
            finally:
                process.terminate()
                try:
                    process.communicate(timeout=3)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.communicate()

    def test_atomic_file(self):
        with tempfile.TemporaryDirectory() as d:
            p=Path(d)/"session.json"
            atomic_json(p,fixture());self.assertEqual(load(p),fixture())

if __name__ == "__main__":
    unittest.main()
