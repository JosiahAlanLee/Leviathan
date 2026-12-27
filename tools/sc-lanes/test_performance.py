import os
import tempfile
import unittest
from unittest.mock import patch, call

import performance


class PerformanceTests(unittest.TestCase):
    def test_period_is_independent_of_headroom(self):
        for n in (0, 64, 512):
            config = performance.configuration(n)
            self.assertIn(f"api.alsa.headroom = {n}\n", config)
            self.assertIn("api.alsa.period-size = 256", config)
            self.assertIn("api.alsa.period-num = 4", config)
            self.assertEqual(config.count("AUX"), 18)
        for bad in (-1, 4097):
            with self.assertRaises(ValueError):
                performance.configuration(bad)

    def test_digi_drives_unconnected_jack_clients(self):
        config = performance.configuration(0)
        self.assertIn("node.always-process = true", config)
        self.assertIn("node.force-quantum = 256", config)
        self.assertIn("monitor = false", config)
        # The default PipeWire dummy driver has priority 20000.
        priority = config.split("priority.driver = ")[1].split()[0]
        self.assertGreater(int(priority), 20000)

    def test_invalid_driver_cpu_never_parks_desktop(self):
        with patch("os.sched_getaffinity", return_value={0, 2}), patch.object(performance, "parked") as park:
            for cpu in (-1, 1, 3):
                with self.assertRaisesRegex(ValueError, "unavailable"), performance.dedicated(0, 1, 2, driver_cpu=cpu):
                    self.fail()
            park.assert_not_called()

    def test_private_driver_placement(self):
        # Simulate a session up to the point where run.py inherits its environment.
        cards = "0 [D003Rack ]: Digi00x\n    Digi 003 GUID 0123456789abcdef"
        ports = "DigiPrivate:playback_AUX0\nDigiPrivate:playback_AUX1"
        for requested, bound, inherited in [(0, 0, None), (5, 5, None), (None, "4", "4")]:
            with (
                self.subTest(requested=requested),
                tempfile.TemporaryDirectory() as runtime,
                patch.dict(os.environ, XDG_RUNTIME_DIR=runtime, LEV_SC_AUDIO_CPU="4"),
                patch("os.sched_getaffinity", return_value={0, 4, 5}),
                patch("pathlib.Path.read_text", side_effect=[cards, "context.objects = [ ]"]),
                patch("pathlib.Path.exists", return_value=True),
                patch.object(performance, "parked"),
                patch.object(performance, "child") as child,
                patch("subprocess.run") as ports_probe,
                patch.object(performance, "bind_audio_loops") as bind,
            ):
                child.return_value.__enter__.return_value.poll.return_value = None
                ports_probe.return_value.stdout = ports
                with performance.dedicated(0, 1, 2, driver_cpu=requested) as (env, server):
                    bind.assert_called_once_with(bound, server.pid)
                    self.assertEqual(env.get("LEV_SC_AUDIO_CPU"), inherited)
                    self.assertEqual(os.environ["LEV_SC_AUDIO_CPU"], "4")

    def test_invalid_outputs_never_touch_desktop(self):
        with patch.object(performance, "pulse") as pulse:
            for ports in [(1, 1), (0, 2), (2, 9)]:
                with self.assertRaises(ValueError), performance.dedicated(0, *ports):
                    self.fail()
            pulse.assert_not_called()

    def test_restore_after_server_failure(self):
        with patch.object(performance, "pulse") as pulse, patch.object(performance, "STATUS") as status:
            status.read_text.return_value = "closed"
            pulse.side_effect = ["8 rack", "2 8\n3 7", "42", "", "", "", "", ""]
            with self.assertRaisesRegex(RuntimeError, "startup"), performance.parked("rack"):
                raise RuntimeError("startup")
            self.assertEqual(pulse.call_args_list[-3:], [
                call("suspend-sink", "rack", "0"),
                call("move-sink-input", "2", "rack"),
                call("unload-module", "42"),
            ])

    def test_partial_move_rolls_back(self):
        with patch.object(performance, "pulse") as pulse:
            pulse.side_effect = ["8 rack", "2 8\n3 8", "42", "", OSError(), "", ""]
            with self.assertRaises(OSError), performance.parked("rack"):
                self.fail()
            self.assertEqual(pulse.call_args_list[-2:], [
                call("move-sink-input", "2", "rack"), call("unload-module", "42")
            ])


if __name__ == "__main__":
    unittest.main()
