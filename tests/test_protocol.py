"""1A/07 may be a live transfer or one historical pull. Nothing else is added."""

from __future__ import annotations

import unittest

from soundcore_diag.protocol import ProtocolError, encode, historical_request, realtime_request


class TransferFlagTests(unittest.TestCase):
    def test_flag_0_is_the_historical_pull(self) -> None:
        frame = historical_request(7)
        self.assertEqual(frame[5:7], b"\x1a\x07")
        self.assertEqual(frame[9:13], b"\x00\x00\x00\x00")
        self.assertEqual(frame[13:17], (7).to_bytes(4, "little"))
        self.assertEqual(frame[17], 0)
        self.assertEqual(len(frame[9:-1]), 9)

    def test_flag_1_is_still_the_live_transfer(self) -> None:
        frame = realtime_request(7)
        self.assertEqual(frame[9:13], b"\x00\x00\x00\x00")
        self.assertEqual(frame[13:17], (7).to_bytes(4, "little"))
        self.assertEqual(frame[17], 1)
        encode(0x1A, 0x07, b"\x00\x00\x00\x00\x02\x00\x00\x00\x01")

    def test_rejected_shapes_stay_rejected(self) -> None:
        rejected = [
            b"\x00\x00\x00\x00\x02\x00\x00\x00\x02",  # flag 2
            b"\x00\x00\x00\x00\x02\x00\x00\x00\xff",
            b"\x01\x00\x00\x00\x02\x00\x00\x00\x01",  # live offset
            b"\xa6\x00\x00\x00\x02\x00\x00\x00\x00",  # historical offset
            (166).to_bytes(4, "little") + b"\x02\x00\x00\x00\x00",
            b"\x00\x00\x00\x00\x00\x00\x00\x00\x00",  # zero file id, flag 0
            b"\x00\x00\x00\x00\x00\x00\x00\x00\x01",  # zero file id, flag 1
            b"\x00\x00\x00\x00\x02\x00\x00\x00",  # short
            b"\x00\x00\x00\x00\x02\x00\x00\x00\x00\x00",  # long
        ]
        for payload in rejected:
            with self.subTest(payload=payload.hex()):
                with self.assertRaises(ProtocolError):
                    encode(0x1A, 0x07, payload)
        for payload in (b"\x01", b"\x02", b"\x00", b""):
            with self.subTest(recording=payload.hex()):
                with self.assertRaises(ProtocolError):
                    encode(0x18, 0x82, payload)
        with self.assertRaises(ProtocolError):
            encode(0x1A, 0x05, b"\x00")
        with self.assertRaises(ProtocolError):
            encode(0x1A, 0x02, b"")
        with self.assertRaises(ProtocolError):
            historical_request(0)
        with self.assertRaises(ProtocolError):
            realtime_request(0)


if __name__ == "__main__":
    unittest.main()
