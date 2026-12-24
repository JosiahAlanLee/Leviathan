import re
import shlex
import unittest
from pathlib import Path
from unittest.mock import patch

import audio_cpu
from sc_runtime import connect_ports, preset_names, server_command


class LaneTests(unittest.TestCase):
    def test_contract(self):
        source = Path(__file__).with_name("presets.scd").read_text()
        bank = preset_names()
        self.assertEqual(len(set(bank)), 12)
        self.assertEqual(len(bank), 12)
        for name in bank:
            body = source.split("SynthDef(\\" + name + ",", 1)[1].split("}).writeDefFile", 1)[0]
            params = re.findall(r"(\w+)=", body.split("|")[1])
            self.assertEqual(params, "out offset freq amp gate color decay air level".split())
            self.assertIn("doneAction: 2", body)
            self.assertIn("Out.ar(out,", body)

    def test_transient_port_visibility(self):
        from subprocess import CompletedProcess
        with patch("subprocess.run") as run, patch("time.sleep"):
            missing = CompletedProcess([], 1, "", "not a valid port")
            run.side_effect = [missing, CompletedProcess([], 0)]
            connect_ports("a", "b")
            self.assertEqual(run.call_count, 2)
            run.side_effect = [missing] * 6
            with self.assertRaisesRegex(RuntimeError, "not a valid port"):
                connect_ports("a", "b")
            run.side_effect = [CompletedProcess([], 1, "", "denied")]
            with self.assertRaisesRegex(RuntimeError, "denied"):
                connect_ports("a", "b")

    def test_local_server(self):
        args = shlex.split(server_command(57110))
        for flag, expected in [("-m", "65536"), ("-B", "127.0.0.1"), ("-o", "16"), ("-u", "57110")]:
            self.assertEqual(args[args.index(flag)+1], expected)

    def test_default_leaves_placement_alone(self):
        with patch.object(audio_cpu.os, "sched_setaffinity", create=True) as pin:
            audio_cpu.bind_audio_loops(None, 0)
            pin.assert_not_called()


if __name__ == "__main__":
    unittest.main()
