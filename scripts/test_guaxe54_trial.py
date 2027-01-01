# SPDX-License-Identifier: GPL-2.0-only
"""Offline tests. Never open a pipe, run MCP, or touch an adapter."""
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import guaxe54_trial as lab


def state(channel=149, **options):
    s = dict(event="state", hardwareId=lab.CARD, effectiveMode="ondemand",
             radio="on" if channel else "off", channel=channel,
             highThroughput=channel == 149, pinChannel=channel or 6,
             idleSeconds=180, quickReleaseOnDemand=False, channelWidth=0,
             supportedOptions=["highThroughput"], deaf=False, modeChanging=False,
             radioTrial=None, scanning=False, stationRetained=False)
    s.update(options)
    return s


def sample(n=0):
    return dict(event="log", line=f"peers 2 | rx action 12, data 0 | unicast rx {n} | sync tree")


def trial():
    t = lab.Trial()
    t.observe(state(0), 0)
    t.observe(state(radio="starting"), 1)
    t.observe(state(), 12)
    for at in range(14, 35, 2):
        t.observe(sample(), at)
    return t


class ChannelTest(unittest.TestCase):
    def setUp(self):
        quiet = patch("builtins.print")
        quiet.start()
        self.addCleanup(quiet.stop)

    def test_apply_two_wakes_and_manual_override(self):
        # Replay the controller loop without opening a system pipe.
        pipe = Mock()
        events = iter([
            (0, state(0)), (1, state(0)), (1, state(0)),  # initial arm and recheck
            (12, state()), (34, state()), (34, state()),  # no traffic, recheck
            (40, state(6)), (220, state(0)), (220, state(0)),  # new wake
            (232, state()), (256, state()), (260, state(pinChannel=44)),
        ])
        now = 0

        def refresh(t):
            nonlocal now
            now, msg = next(events)
            if now == 34:
                for at in range(14, 35, 2):
                    t.observe(sample(), at)
            if now == 256:
                t.observe(sample(14), 235)
            t.observe(msg, now)

        def change(t, dest):
            t.observe(state(0 if dest == lab.FAST else 6, pinChannel=dest[0],
                            highThroughput=dest[1]), now)

        pipe.refresh.side_effect = refresh
        pipe.set_profile.side_effect = change
        with patch.object(lab, "client_idle", return_value=True), \
             patch.object(lab, "connected", return_value=False), \
             patch.object(lab.time, "monotonic", side_effect=lambda: now), \
             patch.object(lab.time, "sleep"), self.assertRaisesRegex(RuntimeError, "outside"):
            lab.run(pipe, SimpleNamespace(apply=True, restore=False, mcp=None))
        self.assertEqual([c.args[1] for c in pipe.set_profile.call_args_list],
                         [lab.FAST, lab.BASE, lab.FAST])

    def test_ready_not_wake_starts_timeout(self):
        t = trial()
        self.assertIsNone(t.target(33.9))
        self.assertEqual(t.target(34), lab.BASE)

    def test_only_released_baseline_can_arm(self):
        for opts in (dict(hardwareId="other"), dict(effectiveMode="dedicated"),
                     dict(pinChannel=44), dict(pinChannel=0), dict(channelWidth=20),
                     dict(idleSeconds=90), dict(radioTrial={}), dict(stationRetained=True),
                     dict(scanning=True), dict(modeChanging=True), dict(supportedOptions=[]),
                     dict(quickReleaseOnDemand=True)):
            t = lab.Trial()
            t.observe(state(0, **opts), 0)
            self.assertIsNone(t.target(1), opts)
        t.observe(state(0), 2)
        self.assertEqual(t.target(3), lab.FAST)

    def test_no_stats_stale_stats_and_gaps(self):
        t = lab.Trial()
        t.observe(state(), 0)
        t.observe(dict(event="log", line="peers 3"), 22)
        self.assertIsNone(t.target(22))
        t = trial()
        self.assertIsNone(t.target(40))
        t.observe(sample(), 50)
        self.assertIsNone(t.target(51))

    def test_direct_traffic_latches_until_release(self):
        t = trial()
        t.observe(sample(1), 35)
        for at in range(36, 81, 2):
            t.observe(sample(), at)
            self.assertIsNone(t.target(at))
        t.observe(state(0, pinChannel=149, highThroughput=True), 82)
        t.observe(state(), 90)
        for at in range(92, 113, 2):
            t.observe(sample(), at)
        self.assertEqual(t.target(112), lab.BASE)

    def step(self, t, pipe, idle=True, connected=False):
        with patch.object(lab, "client_idle", return_value=idle), \
             patch.object(lab, "connected", return_value=connected), \
             patch.object(lab.time, "monotonic", return_value=34):
            t.step(pipe, None)

    def test_one_fallback_and_no_rearm_on_six(self):
        pipe, t = Mock(), trial()
        self.step(t, pipe)
        self.step(t, pipe)
        pipe.set_profile.assert_called_once_with(t, lab.BASE)
        t.observe(state(6), 40)
        self.assertIsNone(t.target(100))
        t.observe(state(0), 240)
        self.assertEqual(t.target(241), lab.FAST)

    def test_busy_or_handshake_blocks_fallback(self):
        for idle, connected in [(False, False), (True, True)]:
            pipe, t = Mock(), trial()
            self.step(t, pipe, idle, connected)
            pipe.set_profile.assert_not_called()
            self.assertTrue(t.locked)

    def test_drain_traffic_before_switching(self):
        for msg in [sample(1), state(0), state(deaf=True), state(pinChannel=44)]:
            pipe, t = Mock(), trial()
            pipe.refresh.side_effect = lambda obj: obj.observe(msg, 34)
            self.step(t, pipe)
            pipe.set_profile.assert_not_called()

    def test_link_local_handshake_and_alternate_ports(self):
        self.assertTrue(lab.link_pending(""))
        self.assertFalse(lab.link_pending("TCP [::]:8771 [::]:0 LISTENING 1"))
        self.assertTrue(lab.link_pending("TCP [fe80::1]:18771 [fe80::2]:12345 ESTABLISHED 1"))
        self.assertTrue(lab.link_pending("TCP [fe80::1]:12345 [fe80::2]:8771 SYN_SENT 1"))

    def test_status_is_read_only_and_restore_requires_release(self):
        pipe = Mock()
        pipe.refresh.side_effect = lambda t: t.observe(state(0, pinChannel=149, highThroughput=True), 0)
        args = SimpleNamespace(mcp=None, apply=False, restore=False)
        lab.run(pipe, args)
        pipe.set_profile.assert_not_called()
        args.restore = True
        with patch.object(lab, "client_idle", return_value=True):
            lab.run(pipe, args)
        pipe.set_profile.assert_called_once()
        self.assertEqual(pipe.set_profile.call_args.args[1], lab.BASE)
        pipe.refresh.side_effect = lambda t: t.observe(state(), 0)
        with self.assertRaises(RuntimeError):
            lab.run(pipe, args)
        pipe.set_profile.assert_called_once()


if __name__ == "__main__":
    unittest.main()
