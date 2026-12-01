import unittest
import socket
import threading
import time
from bytebus_lan import Frame, Receiver, route_table, relay, endpoint

class Tests(unittest.TestCase):
    def test_vector(self):
        frame = Frame(0, 0x1234, 1, 2, 3, 4)
        wire = bytes.fromhex("42424c31010034120100000000000000020000000000000003000000000000000400000000000000")
        self.assertEqual(frame.pack(), wire)
        self.assertEqual(Frame.unpack(wire), frame)
        for bad in (wire[:-1], wire+b"\0", b"XXXX"+wire[4:], wire[:4]+b"\2"+wire[5:]):
            with self.assertRaises(ValueError):
                Frame.unpack(bad)

    def test_receiver(self):
        rx = Receiver(1)
        def f(word, seq, pub=0, sess=1, micros=0):
            return Frame(word, 1, sess, seq, pub, micros)
        self.assertTrue(rx.accept(f(0, 1), 1))
        self.assertEqual(rx.word(1.1), 0)
        self.assertFalse(rx.accept(f(10, 1), 1.5))
        self.assertIsNone(rx.word(1.75))
        self.assertTrue(rx.accept(f(7, 2, 1), 2))
        self.assertFalse(rx.accept(f(8, 3, 0), 2.1))
        self.assertFalse(rx.accept(f(9, 1, sess=2), 2.1))
        self.assertTrue(rx.accept(f(9, 1, sess=2), 3))
        self.assertFalse(rx.accept(f(7, 4, sess=1), 4))
        self.assertTrue(rx.accept(f(None, 2, sess=2), 4))
        self.assertIsNone(rx.word(4))

    def test_real_udp(self):
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as a, socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as b:
            a.bind(("127.0.0.1", 0))
            b.bind(("127.0.0.1", 0))
            b.settimeout(1)
            frame = Frame(0xA5, 3, 8, 1, 0, 10)
            a.sendto(frame.pack(), b.getsockname())
            data, sender = b.recvfrom(41)
            self.assertEqual(sender, a.getsockname())
            self.assertEqual(Frame.unpack(data), frame)

    def test_routes(self):
        cfg={"bind":"127.0.0.1:9488","routes":[
            {"from":"127.0.0.1:9489","stream":1,"to":["127.0.0.1:9490","127.0.0.1:9491"]}]}
        self.assertEqual(len(route_table(cfg)[1]), 1)
        cfg["routes"][0]["to"].append(cfg["bind"])
        with self.assertRaises(ValueError): route_table(cfg)
        with self.assertRaises(ValueError): endpoint("8.8.8.8:53")

if __name__ == "__main__":
    unittest.main()
