# SPDX-License-Identifier: GPL-2.0-only
"""Unit tests for windrop's patched AirDrop engine."""
import gzip
import http.client
import io
import json
import os
import sys
import tempfile
import threading
import unittest
import zlib
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

if len(sys.argv) < 2:
    sys.exit('usage: test-engine-features.py <patched airdrop dir> [unittest args]')

sys.path.insert(0, sys.argv[1])
del sys.argv[1]

import engine  # noqa: E402
import mdns  # noqa: E402
import receiver  # noqa: E402
import sender  # noqa: E402
import transfer  # noqa: E402


class MdnsLinkRecoveryTests(unittest.TestCase):
    @staticmethod
    def link_error(code):
        error = OSError('interface unavailable')
        error.winerror = code
        return error

    def test_browser_stops_io_on_dead_interface_and_recovers(self):
        old, fresh = mock.Mock(), mock.Mock()
        old.sendto.side_effect = self.link_error(10065)
        fresh.recvfrom.side_effect = TimeoutError
        clock = SimpleNamespace(now=100.0)
        with mock.patch.object(mdns, 'open_socket', side_effect=[old, self.link_error(10049), fresh]) as opened, \
                mock.patch.object(mdns.time, 'monotonic', side_effect=lambda: clock.now), \
                mock.patch.object(mdns.time, 'sleep') as sleep:
            browser = mdns.Browser('_airdrop._tcp.local', 2, own_address='fe80::1')
            self.assertEqual(browser.poll(), {})
            self.assertTrue(browser.link_faulted)
            for _ in range(10):
                self.assertEqual(browser.poll(), {})
            sleep.assert_called_with(mdns.QUERY_PERIOD_S)
            old.sendto.assert_called_once()
            old.recvfrom.assert_not_called()
            self.assertEqual(opened.call_count, 1)
            clock.now = 101.0
            self.assertEqual(browser.poll(), {})
            self.assertEqual(opened.call_count, 2)
            clock.now = 102.0
            browser.poll()
            self.assertEqual(opened.call_count, 2)
            clock.now = 103.0
            browser.poll()
            self.assertEqual(opened.call_count, 3)
            self.assertFalse(browser.link_faulted)
            old.close.assert_called_once()
            fresh.sendto.assert_called_once()
            browser.close()
            fresh.close.assert_called_once()

    def test_announce_does_not_send_goodbye_on_faulted_route(self):
        sock = mock.Mock()
        sock.sendto.side_effect = self.link_error(10051)
        with mock.patch.object(mdns, 'open_socket', return_value=sock):
            announcer = mdns.Announcer(mock.Mock(), 2)
            announcer.thread = mock.Mock()
            announcer._send(b'present')
            announcer.stop()
        sock.sendto.assert_called_once()
        sock.close.assert_called_once()


class ChunkedBodyTests(unittest.TestCase):
    """An iPhone may finish a metadata body without the closing zero chunk."""

    def read(self, wire):
        return transfer.read_small_body(io.BytesIO(wire), {'Transfer-Encoding': 'chunked'})

    def test_a_body_that_ends_without_its_closing_chunk_is_kept(self):
        self.assertEqual(self.read(b'5\r\nhello\r\n6\r\n world\r\n'), b'hello world')

    def test_a_body_closed_right_after_the_closing_chunk_is_kept(self):
        self.assertEqual(self.read(b'5\r\nhello\r\n0\r\n'), b'hello')

    def test_chunk_data_may_end_with_a_lone_lf(self):
        self.assertEqual(self.read(b'5\r\nhello\n0\r\n\r\n'), b'hello')

    def test_an_empty_chunked_body_is_still_refused(self):
        with self.assertRaises(transfer.RequestBodyError):
            self.read(b'')


class LinkExtractionTests(unittest.TestCase):
    def test_plain_web_link(self):
        ask = {'TransferType': {'links': True}, 'Items': ['https://example.org/page']}
        self.assertEqual(transfer.extract_web_links(ask), ['https://example.org/page'])

    def test_bilibili_share_text_extracts_url(self):
        ask = {
            'TransferType': {'links': True},
            'Items': ['【实测 Windows 原生隔空投送】 https://b23.tv/abc1234）'],
        }
        self.assertEqual(transfer.extract_web_links(ask), ['https://b23.tv/abc1234'])

    def test_items_without_transfer_type_when_no_files(self):
        ask = {'Items': ['https://www.bilibili.com/video/BV1xx411c7mD']}
        self.assertEqual(
            transfer.extract_web_links(ask),
            ['https://www.bilibili.com/video/BV1xx411c7mD'],
        )

    def test_dict_item_with_url(self):
        ask = {'Items': [{'Title': 'Video', 'URL': 'https://b23.tv/xyz999'}]}
        self.assertEqual(transfer.extract_web_links(ask), ['https://b23.tv/xyz999'])

    def test_rejects_file_and_javascript_schemes(self):
        ask = {
            'TransferType': {'links': True},
            'Items': ['file:///C:/Windows/win.ini', 'javascript:alert(1)'],
        }
        self.assertEqual(transfer.extract_web_links(ask), [])

    def test_extracts_url_from_mixed_files_and_items(self):
        ask = {
            'TransferType': {'files': True},
            'Files': [{'FileName': 'cover.jpeg'}],
            'Items': ['【视频标题】 https://b23.tv/mixed123'],
        }
        self.assertEqual(transfer.extract_web_links(ask), ['https://b23.tv/mixed123'])

    def test_save_preview_icon_jpeg_and_rejects_junk(self):
        fake_jpg = b'\xff\xd8\xff\xe0' + b'\x00' * 32
        path = transfer.save_preview_icon({'FileIcon': fake_jpg}, 't1')
        self.assertTrue(path.endswith('.jpg'))
        self.assertTrue(os.path.isfile(path))
        os.unlink(path)
        self.assertEqual(transfer.save_preview_icon({'FileIcon': b'not an image at all!'}, 't2'), '')


class UploadCompletionTests(unittest.TestCase):
    archive = b''.join(transfer.cpio.write_archive([('./sample.txt', 0o100644, 5, 0, [b'hello'])]))

    def test_complete_codec_and_cpio_across_split_writes(self):
        compressed = zlib.compress(self.archive)
        bodies = [gzip.compress(self.archive),
                  len(compressed).to_bytes(4, 'big') + compressed,
                  (0x80000000 | len(self.archive)).to_bytes(4, 'big') + self.archive]
        for body in bodies:
            with self.subTest(prefix=body[:4]):
                watched = transfer.EndWatchingFile(io.BytesIO(), lambda: None)
                for byte in body[:-1]:
                    watched.write(bytes([byte]))
                    self.assertFalse(watched.at_stream_end)
                watched.write(body[-1:])
                self.assertTrue(watched.at_stream_end)
                watched.write(b'\x80')
                self.assertFalse(watched.at_stream_end)

    def receive(self, payload, tail, dest):
        # End-of-input models a silent, still-connected sender. Record which
        # timeout is active at the exact read that stalled.
        deadline = transfer.ReadDeadline()
        request = mock.Mock()
        request.timeout = deadline.idle_seconds
        request.settimeout.side_effect = lambda value: setattr(request, 'timeout', value)

        class Input(io.BytesIO):
            def read(self, size):
                data = super().read(size)
                if not data:
                    self.stalled_timeout = request.timeout
                    raise TimeoutError(request.timeout)
                return data

            def readline(self, size):
                data = super().readline(size)
                if not data.endswith(b'\n'):
                    raise TimeoutError(request.timeout)
                return data

        body = b'%x\r\n' % len(payload) + payload + b'\r\n' + tail
        handler = SimpleNamespace(request=request, rfile=Input(body), headers={},
                                  server=SimpleNamespace(settings=SimpleNamespace(dest=dest)))
        with tempfile.TemporaryFile() as raw:
            result = receiver.Handler.receive_archive(handler, raw, transfer.ReceiveBudget(dest, 30),
                                                      ('chunked', None), deadline, 'test', None)
        if not result[1]:
            self.assertEqual(handler.rfile.stalled_timeout, transfer.COMPLETE_CHUNK_WAIT_SECONDS)
        self.assertEqual(request.timeout, deadline.idle_seconds)
        return result

    def test_missing_and_explicit_terminators_store_identical_files(self):
        for tail in (b'', b'0\r\n\r\n'):
            with self.subTest(tail=tail), tempfile.TemporaryDirectory() as dest:
                names, ended = self.receive(gzip.compress(self.archive), tail, dest)
                self.assertEqual(names, ['sample.txt'])
                self.assertEqual(ended, bool(tail))
                self.assertEqual((Path(dest) / names[0]).read_bytes(), b'hello')

    def test_silent_partial_header_and_invalid_archives_do_not_publish(self):
        full = gzip.compress(self.archive)
        stored = (0x80000000 | len(self.archive)).to_bytes(4, 'big') + self.archive
        cut_block = zlib.compress(self.archive)[:-1]
        incomplete_then_stored = len(cut_block).to_bytes(4, 'big') + cut_block + stored
        for payload, tail in ((full, b'0'), (incomplete_then_stored, b''), (full[:-4], b''), (full + b'x', b''),
                              (stored + b'\x80', b''), (gzip.compress(self.archive[:32]), b'')):
            with self.subTest(length=len(payload), tail=tail), tempfile.TemporaryDirectory() as dest:
                with self.assertRaises(TimeoutError) as stall:
                    self.receive(payload, tail, dest)
                self.assertEqual(stall.exception.args, (transfer.READ_IDLE_TIMEOUT_SECONDS,))
                self.assertEqual(list(Path(dest).iterdir()), [])


class MediaCapabilitiesTests(unittest.TestCase):
    def tearDown(self):
        os.environ.pop('WINDROP_MEDIA_MODE', None)

    def test_default_is_compatible_v1(self):
        os.environ.pop('WINDROP_MEDIA_MODE', None)
        caps = json.loads(receiver._media_capabilities().decode())
        self.assertEqual(caps, {'Version': 1})

    def test_original_mode_advertises_heic_and_hevc(self):
        os.environ['WINDROP_MEDIA_MODE'] = 'original'
        caps = json.loads(receiver._media_capabilities().decode())
        self.assertEqual(caps['Version'], 3)
        self.assertTrue(caps['SupportsAdjustmentBaseResources'])
        hvc1 = caps['Codecs']['hvc1']['Profiles']
        self.assertEqual(hvc1['VTSupportedProfiles'], [1, 2, 3, 4])
        self.assertTrue(hvc1['VTIsHDRAllowedOnDevice'])
        self.assertEqual(hvc1['VTDoViSupportedProfiles'], ['05', '08'])
        self.assertIn('hvc1', caps['Codecs']['CodecSupport']['VTCodecSupportDict'])
        subtypes = caps['ContainerFormats']['public.heif-standard']['HeifSubtypes']
        for uti in ('public.heic', 'public.heif', 'public.heics', 'public.avci', 'public.avif'):
            self.assertIn(uti, subtypes)
        self.assertEqual(caps['Vendor']['com.apple']['LivePhotoFormatVersion'], '1')


class BeaconCoordinationTests(unittest.TestCase):
    def setUp(self):
        sender.Beacon._owner = None
        sender.Beacon._refs = 0
        sender.Beacon._looking_refs = 0

    def tearDown(self):
        sender.Beacon._owner = None
        sender.Beacon._refs = 0
        sender.Beacon._looking_refs = 0

    def test_single_publisher_with_rising_edge_when_looking_joins_standby(self):
        started = []

        class FakeProc:
            def __init__(self, env):
                self.env = env
                self.stdout = mock.Mock()
                self.stdout.readline.return_value = sender.BEACON_READY + '\n'
                self.terminated = False

            def poll(self):
                return 0 if self.terminated else None

            def terminate(self):
                self.terminated = True

            def wait(self):
                return 0

        def fake_popen(cmd, **kwargs):
            proc = FakeProc(kwargs.get('env', {}))
            started.append(proc)
            return proc

        def read_text(path):
            with open(path, encoding='ascii') as handle:
                return handle.read().strip()

        with mock.patch.object(sender.subprocess, 'Popen', side_effect=fake_popen):
            with sender.Beacon(standby_pulse=60, role='standby') as standby:
                self.assertEqual(len(started), 1)
                mode_file = started[0].env['WINDROP_BEACON_MODE']
                pulse_file = started[0].env['WINDROP_BEACON_PULSE']
                self.assertEqual(read_text(mode_file), 'standby')
                self.assertFalse(os.path.exists(pulse_file))
                with sender.Beacon(role='looking') as looking:
                    # Must NOT spawn a second WinRT BLE publisher, MUST switch mode to
                    # looking, and MUST trigger a fresh 2.5 s rising-edge repulse.
                    self.assertEqual(len(started), 1)
                    self.assertTrue(looking.on)
                    self.assertEqual(read_text(mode_file), 'looking')
                    self.assertTrue(os.path.exists(pulse_file))
                # Exiting looking restores standby mode without killing standby publisher.
                self.assertFalse(started[0].terminated)
                self.assertEqual(read_text(mode_file), 'standby')
            self.assertTrue(started[0].terminated)

    def run_receiving(self, ticks):
        """ticks: (now, seconds receiving or None, sending)"""
        stop = threading.Event()
        looking = engine.Looking(mock.Mock(), None, None)
        beacon = mock.MagicMock()
        beacon.__enter__.return_value = beacon
        beacon.on = True
        browser = mock.Mock()
        browser.instances.devices.return_value = {}
        now, since, held = 0.0, None, []
        beacon.hold.side_effect = lambda on: held.append((now, on)) or True
        looking.receiving_for = lambda: since
        steps = iter(ticks)

        def poll():
            nonlocal now, since
            tick = next(steps, None)
            if tick is None:
                stop.set()
                return
            now, since, sending = tick
            if sending:
                looking.keep_alive('phone', 6.0)

        browser.poll.side_effect = poll
        with mock.patch.object(engine.sender, 'Beacon', return_value=beacon), \
                mock.patch.object(engine.mdns, 'Browser', return_value=browser), \
                mock.patch.object(engine.time, 'monotonic', side_effect=lambda: now):
            looking._run(1, stop)
        return held

    def test_long_receive_pauses_the_beacon_until_it_is_over(self):
        self.assertEqual(self.run_receiving([
            (100, None, False), (101, 1, False), (103, 3, False), (110, 10, False),
            (111, None, False), (114, None, False), (115, None, False), (120, None, False),
        ]), [(103, True), (115, False)])

    def test_short_receive_leaves_the_beacon_alone(self):
        self.assertEqual(self.run_receiving([
            (100, 0, False), (102, 2, False), (103, None, False), (110, None, False)]), [])

    def test_send_keeps_or_brings_back_the_beacon(self):
        self.assertEqual(self.run_receiving([
            (100, 5, True), (104, 9, False), (107, 12, False), (108, 13, True)]),
            [(107, True), (108, False)])

    def test_closing_the_window_mid_receive_clears_the_pause(self):
        self.assertEqual(self.run_receiving([(100, 5, False), (101, 6, False)]),
                         [(100, True), (101, False)])

    def test_hold_file_follows_the_pause(self):
        with tempfile.TemporaryDirectory() as folder:
            beacon = sender.Beacon()
            beacon.on = True
            beacon._pulse_file = os.path.join(folder, 'b.pulse')
            self.assertTrue(beacon.hold(True))
            self.assertTrue(os.path.exists(beacon._pulse_file + '.hold'))
            self.assertTrue(beacon.hold(False))
            self.assertEqual(os.listdir(folder), [])
            beacon.hold(True)
            beacon._close_owner()
            self.assertEqual(os.listdir(folder), [])

    def run_looking(self, ticks, *, stop_before_poll_returns=False):
        stop = threading.Event()
        events = mock.Mock()
        looking = engine.Looking(events, None, None)
        beacon = mock.MagicMock()
        beacon.__enter__.return_value = beacon
        beacon.on = True
        browser = mock.Mock()
        pulses = []
        now = 100.0
        beacon.repulse.side_effect = lambda: pulses.append(now) or True
        steps = iter(ticks)

        def poll():
            nonlocal now
            tick = next(steps, None)
            if tick is None:
                stop.set()
                return
            now, keys, reason = tick
            if reason:
                looking.repulse_beacon(reason)
            for key in keys:
                if key not in looking._peers:
                    peer = engine.Peer('fe80::1', 8770)
                    peer.name = key
                    looking._peers[key] = peer
            browser.instances.devices.return_value = {key: ('fe80::1', 8770) for key in keys}
            if stop_before_poll_returns and reason == 'post_send':
                stop.set()

        browser.poll.side_effect = poll
        with mock.patch.object(engine.sender, 'Beacon', return_value=beacon), \
                mock.patch.object(engine.mdns, 'Browser', return_value=browser), \
                mock.patch.object(engine.time, 'monotonic', side_effect=lambda: now):
            looking._run(1, stop)
        return looking, events, pulses

    def test_idle_peer_gone_does_not_repulse_ble(self):
        _, events, pulses = self.run_looking([
            (100, ['phone'], None), (120, [], None),
            (140, ['phone'], None), (160, [], None),
        ])
        self.assertEqual(events.say.call_args_list.count(mock.call('peer_gone', id='phone')), 2)
        self.assertEqual(pulses, [])

    def test_post_send_repulses_once_after_grace_and_cooldown(self):
        _, _, pulses = self.run_looking([
            (100, ['phone'], 'send_refused'),
            (102, ['phone'], 'post_send'),
            (104, ['phone'], 'post_send'),
            (105, [], None), (112, [], None), (114, [], None), (115, [], None),
            (140, ['phone'], None), (160, [], None),
        ])
        self.assertEqual(pulses, [100, 115])

    def test_post_send_does_not_require_a_peer_to_expire(self):
        _, _, pulses = self.run_looking([
            (100, ['phone'], 'post_send'), (107, ['phone'], None),
            (108, ['phone'], None), (130, ['phone'], None),
        ])
        self.assertEqual(pulses, [108])

    def test_stopping_discovery_drops_the_scheduled_pulse(self):
        looking, _, pulses = self.run_looking([(100, ['phone'], 'post_send')], stop_before_poll_returns=True)
        self.assertEqual(pulses, [])
        self.assertIsNone(looking._post_send_repulse_at)

    def test_standby_does_not_periodically_repulse_ble(self):
        engine_path = os.path.join(os.path.dirname(sender.__file__), 'engine.py')
        with open(engine_path, encoding='utf-8') as handle:
            src = handle.read()
        self.assertNotIn('standby_pulse=60', src)


class ArchiveMemberTests(unittest.TestCase):
    def test_hundreds_of_live_photos_fit(self):
        # 118 items with 82 Live Photos passed 512 archive members (#377).
        budget = transfer.ExtractionBudget(1)
        for _ in range(5000):
            budget.count_member()
        self.assertGreaterEqual(transfer.MAX_ARCHIVE_MEMBERS, 5000)

    def test_member_count_is_still_bounded(self):
        budget = transfer.ExtractionBudget(1)
        budget.members = transfer.MAX_ARCHIVE_MEMBERS
        with self.assertRaises(transfer.UploadLimitError):
            budget.count_member()


class SendAskRetryTests(unittest.TestCase):
    def _make_sending(self, peer):
        events = mock.Mock()
        settings = SimpleNamespace(name='TestPC')
        looking = mock.Mock()
        looking.peer.return_value = peer
        looking.find.return_value = None
        sending = engine.Sending(events, settings, looking, context=None)
        watch = engine.SendWatch(events, 's1', 100)
        watch.peer_key = 'peer1'
        sending._watches['s1'] = watch
        return sending, watch, events, looking

    def test_retries_remote_disconnected_before_ask_accepted(self):
        peer = SimpleNamespace(address='fe80::1', port=8770, name='iPhone')
        sending, watch, events, looking = self._make_sending(peer)
        calls = []

        def fake_deliver(addr, port, scope, ctx, name, files, w):
            calls.append(port)
            if len(calls) == 1:
                raise ConnectionRefusedError('refused')
            if len(calls) == 2:
                w.connected(SimpleNamespace(sock=None))
                raise http.client.RemoteDisconnected('Remote end closed connection without response')
            w.connected(SimpleNamespace(sock=None))
            w.accepted(100)
            return engine.sender.SENT

        with mock.patch.object(engine.sender, 'deliver', side_effect=fake_deliver), \
                mock.patch.object(engine.time, 'sleep'):
            sending._run(watch, peer, [], 1)

        self.assertEqual(len(calls), 3)
        looking.repulse_beacon.assert_any_call('send_refused')
        looking.repulse_beacon.assert_any_call('post_send')
        events.say.assert_any_call('send', id='s1', state=engine.sender.SENT, total=100, done=100)

    def test_does_not_retry_remote_disconnected_after_accepted(self):
        peer = SimpleNamespace(address='fe80::1', port=8770, name='iPhone')
        sending, watch, events, _ = self._make_sending(peer)
        calls = []

        def fake_deliver(addr, port, scope, ctx, name, files, w):
            calls.append(port)
            w.connected(SimpleNamespace(sock=None))
            w.accepted(100)
            raise http.client.RemoteDisconnected('Remote end closed connection without response')

        with mock.patch.object(engine.sender, 'deliver', side_effect=fake_deliver), \
                mock.patch.object(engine.time, 'sleep'):
            sending._run(watch, peer, [], 1)

        self.assertEqual(len(calls), 1)
        events.say.assert_any_call(
            'send', id='s1', state='failed', total=100, reason='broken',
            detail='Remote end closed connection without response',
        )

    def test_caps_ask_drop_retries_and_reports_broken(self):
        peer = SimpleNamespace(address='fe80::1', port=8770, name='iPhone')
        sending, watch, events, _ = self._make_sending(peer)
        calls = []

        def fake_deliver(addr, port, scope, ctx, name, files, w):
            calls.append(port)
            w.connected(SimpleNamespace(sock=None))
            raise http.client.RemoteDisconnected('Remote end closed connection without response')

        with mock.patch.object(engine.sender, 'deliver', side_effect=fake_deliver), \
                mock.patch.object(engine.time, 'sleep'):
            sending._run(watch, peer, [], 1)

        self.assertEqual(len(calls), 4)
        events.say.assert_any_call(
            'send', id='s1', state='failed', total=100, reason='broken',
            detail='Remote end closed connection without response',
        )

    def test_clears_reached_so_refused_after_ask_drop_still_retries(self):
        peer1 = SimpleNamespace(address='fe80::1', port=8770, name='iPhone')
        peer2 = SimpleNamespace(address='fe80::1', port=51234, name='iPhone')
        sending, watch, events, looking = self._make_sending(peer1)
        looking.peer.side_effect = [peer1, peer2]
        calls = []

        def fake_deliver(addr, port, scope, ctx, name, files, w):
            calls.append(port)
            if len(calls) == 1:
                w.connected(SimpleNamespace(sock=None))
                raise http.client.RemoteDisconnected('Remote end closed connection without response')
            if len(calls) == 2:
                raise ConnectionRefusedError('refused')
            w.connected(SimpleNamespace(sock=None))
            w.accepted(100)
            return engine.sender.SENT

        with mock.patch.object(engine.sender, 'deliver', side_effect=fake_deliver), \
                mock.patch.object(engine.time, 'sleep'):
            sending._run(watch, peer1, [], 1)

        self.assertEqual(calls, [8770, 8770, 51234])
        events.say.assert_any_call('send', id='s1', state=engine.sender.SENT, total=100, done=100)


class PeerAddressTests(unittest.TestCase):
    """An ask must name the sender's address, not only its display name."""

    class Recorder:
        def __init__(self):
            self.events = []

        def say(self, event, **fields):
            self.events.append({'event': event, **fields})

    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        self.heard = self.Recorder()
        settings = SimpleNamespace(ask=False, dest=self.folder.name)
        self.incoming = engine.Incoming(self.heard, settings)

    @staticmethod
    def ask(name, files=1):
        return {
            'SenderComputerName': name,
            'SenderModelName': 'iPhone',
            'Files': [{'FileName': f'item{number}.jpg', 'FileSize': 10,
                       'FileType': 'public.jpeg'} for number in range(files)],
        }

    def test_asked_incoming_and_stored_carry_the_sender_address(self):
        address = 'fe80::807e:34ff:fe56:c1c9'
        accepted = self.incoming.asked(self.ask('doubao-iPhobos'), address, lambda: False)
        self.assertIsNotNone(accepted)
        self.incoming.upload_started(accepted, 'upload-1', 10)
        self.incoming.upload_progress(accepted, 5)
        self.incoming.stored(accepted, ['item0.jpg'])
        for event in self.heard.events:
            if event['event'] in ('asked', 'answered', 'incoming', 'stored'):
                self.assertEqual((event['peer'], event['address']), (address, address),
                                 f"{event['event']} lost the sender address")

    def test_two_senders_with_one_name_keep_their_own_address(self):
        first, second = 'fe80::1', 'fe80::2'
        self.incoming.asked(self.ask('doubao-iPhobos'), first, lambda: False)
        self.incoming.asked(self.ask('doubao-iPhobos'), second, lambda: False)
        asked = [event for event in self.heard.events if event['event'] == 'asked']
        self.assertEqual([event['address'] for event in asked], [first, second])

    def test_upload_without_an_ask_still_carries_its_address(self):
        address = 'fe80::3'
        self.incoming.upload_started(None, 'upload-2', 10, address=address)
        for event in self.heard.events:
            self.assertEqual((event['peer'], event['address']), (address, address))

    def test_peer_event_reports_its_address(self):
        heard = self.Recorder()
        looking = engine.Looking(heard, None, None)
        key = 'fe80::807e:34ff:fe56:c1c9'
        peer = engine.Peer(key, 8770)
        looking._peers[key] = peer
        with mock.patch.object(sender, 'receiver_identity', return_value=('doubao-iPhobos', 'iPhone')):
            looking._probe(key, peer, None, engine.threading.Event())
        peer_event = next(event for event in heard.events if event['event'] == 'peer')
        self.assertEqual((peer_event['id'], peer_event['address']), (key, key))


class SendNativeUrlTests(unittest.TestCase):
    def test_outgoing_urls_validates_schemes(self):
        self.assertEqual(
            sender.outgoing_urls([' https://www.apple.com ', 'http://example.org/a?b=1']),
            ['https://www.apple.com', 'http://example.org/a?b=1'],
        )
        for bad in ([], ['file:///C:/Windows/win.ini'], ['javascript:alert(1)'], ['https://example.com has space']):
            with self.subTest(bad=bad):
                with self.assertRaises(sender.Unsendable) as ctx:
                    sender.outgoing_urls(bad)
                self.assertEqual(ctx.exception.kind, 'not_a_link')

    def test_link_ask_body_matches_apple_links_format(self):
        body = sender.link_ask_body('TestPC', ['https://www.apple.com'], 'TID-1')
        self.assertEqual(body['TransferID'], {'id': 'TID-1'})
        self.assertEqual(body['TransferType'], {'links': {}})
        self.assertEqual(body['BundleID'], 'com.apple.mobilesafari')
        self.assertEqual(body['SenderComputerName'], 'TestPC')
        self.assertEqual(body['Items'], ['https://www.apple.com'])
        self.assertEqual(body['Files'], [])
        self.assertFalse(body['ConvertMediaFormats'])

    def test_deliver_urls_completes_on_ask_200_without_upload(self):
        watch = mock.Mock()
        fake_conn = mock.Mock()
        with mock.patch.object(sender, 'Connection', return_value=fake_conn), \
                mock.patch.object(sender, 'post_plist', return_value=(200, b'')) as post:
            outcome = sender.deliver_urls('fe80::1', 8770, 1, None, 'TestPC', ['https://www.apple.com'], watch)
        self.assertEqual(outcome, sender.SENT)
        post.assert_called_once()
        self.assertEqual(post.call_args.args[1], '/Ask')
        self.assertEqual(post.call_args.args[2]['Items'], ['https://www.apple.com'])
        self.assertEqual(post.call_args.args[2]['TransferType'], {'links': {}})
        fake_conn.request.assert_not_called()
        watch.accepted.assert_called_once_with(0)
        fake_conn.close.assert_called_once()

    def test_deliver_urls_returns_declined_on_non_200(self):
        watch = mock.Mock()
        fake_conn = mock.Mock()
        with mock.patch.object(sender, 'Connection', return_value=fake_conn), \
                mock.patch.object(sender, 'post_plist', return_value=(417, b'')):
            outcome = sender.deliver_urls('fe80::1', 8770, 1, None, 'TestPC', ['https://www.apple.com'], watch)
        self.assertEqual(outcome, sender.DECLINED)
        watch.accepted.assert_not_called()
        fake_conn.close.assert_called_once()

    def test_sending_run_routes_urls_to_deliver_urls_with_retry(self):
        peer = SimpleNamespace(address='fe80::1', port=8770, name='iPad')
        events = mock.Mock()
        settings = SimpleNamespace(name='TestPC')
        looking = mock.Mock()
        looking.peer.return_value = peer
        looking.find.return_value = None
        sending = engine.Sending(events, settings, looking, context=None)
        watch = engine.SendWatch(events, 'u1', 0)
        watch.peer_key = 'peer1'
        sending._watches['u1'] = watch

        calls = []

        def fake_deliver_urls(addr, port, scope, ctx, name, urls, w):
            calls.append(urls)
            w.connected(SimpleNamespace(sock=None))
            if len(calls) == 1:
                raise http.client.RemoteDisconnected('closed before /Ask')
            w.accepted(0)
            return engine.sender.SENT

        with mock.patch.object(engine.sender, 'deliver_urls', side_effect=fake_deliver_urls), \
                mock.patch.object(engine.time, 'sleep'):
            sending._run(watch, peer, [], 1, urls=['https://www.apple.com'])

        self.assertEqual(len(calls), 2)
        self.assertEqual(calls[0], ['https://www.apple.com'])
        events.say.assert_any_call('send', id='u1', state=engine.sender.SENT, total=0, done=0)


class TimestampPreservationTests(unittest.TestCase):
    def tearDown(self):
        transfer.PRESERVE_TIMESTAMPS = True

    @staticmethod
    def _appledouble_dates(ctime, mtime, atime):
        import struct
        off = 946684800
        unset = -2147483648
        c_rel = unset if ctime is None else int(ctime - off)
        m_rel = unset if mtime is None else int(mtime - off)
        a_rel = unset if atime is None else int(atime - off)
        payload = struct.pack('>iiii', c_rel, m_rel, unset, a_rel)
        # Magic (4) + Version (4) + Filler (16) + Count=1 (2) + Entry(id=7, off=38, len=16)
        head = b'\x00\x05\x16\x07\x00\x02\x00\x00' + (b'\x00' * 16) + struct.pack('>HIII', 1, 7, 38, 16)
        return head + payload

    def test_cpio_portable_and_new_ascii_mtime_aligns_all_timestamps(self):
        ts = 1715000123  # 2024-05-06 13:48:43 UTC
        raw = b''.join(transfer.cpio.write_archive([
            ('.', transfer.cpio.DIRECTORY_MODE, 0, ts, ()),
            ('./doc.txt', transfer.cpio.FILE_MODE, 5, ts, [b'hello']),
        ]))
        with tempfile.TemporaryDirectory() as dest, tempfile.TemporaryFile() as body:
            body.write(gzip.compress(raw))
            stored = transfer.store_upload(body, dest, 'ts1', transfer.ReceiveBudget(dest, 30))
            self.assertEqual(stored, ['doc.txt'])
            self.assertEqual(stored[0].mtime, ts)
            st = os.stat(os.path.join(dest, 'doc.txt'))
            self.assertEqual(int(st.st_mtime), ts)
            self.assertEqual(int(st.st_atime), ts)
            if os.name == 'nt':
                self.assertEqual(int(getattr(st, 'st_birthtime', st.st_ctime)), ts)

    def test_appledouble_entry7_preserves_distinct_create_modify_access_times(self):
        ct, mt, at = 1700000100, 1710000200, 1720000300
        ad = self._appledouble_dates(ct, mt, at)
        # Put AppleDouble AFTER the main file to verify order-independent matching.
        raw = b''.join(transfer.cpio.write_archive([
            ('./report.pdf', transfer.cpio.FILE_MODE, 4, 1600000000, [b'%PDF']),
            ('./._report.pdf', transfer.cpio.FILE_MODE, len(ad), 1600000000, [ad]),
        ]))
        with tempfile.TemporaryDirectory() as dest, tempfile.TemporaryFile() as body:
            body.write(gzip.compress(raw))
            stored = transfer.store_upload(body, dest, 'ts2', transfer.ReceiveBudget(dest, 30))
            self.assertEqual(stored, ['report.pdf'])
            self.assertEqual((stored[0].ctime, stored[0].mtime, stored[0].atime), (ct, mt, at))
            st = os.stat(os.path.join(dest, 'report.pdf'))
            self.assertEqual(int(st.st_mtime), mt)
            self.assertEqual(int(st.st_atime), at)
            if os.name == 'nt':
                self.assertEqual(int(getattr(st, 'st_birthtime', st.st_ctime)), ct)

    def test_preserve_timestamps_disabled_keeps_current_time_and_omits_event_times(self):
        ts = 1700000000
        transfer.PRESERVE_TIMESTAMPS = False
        raw = b''.join(transfer.cpio.write_archive([
            ('./fresh.txt', transfer.cpio.FILE_MODE, 3, ts, [b'abc']),
        ]))
        with tempfile.TemporaryDirectory() as dest, tempfile.TemporaryFile() as body:
            body.write(gzip.compress(raw))
            stored = transfer.store_upload(body, dest, 'ts3', transfer.ReceiveBudget(dest, 30))
            st = os.stat(os.path.join(dest, 'fresh.txt'))
            self.assertGreater(st.st_mtime, ts + 86400)

            heard = []
            events = SimpleNamespace(say=lambda ev, **kw: heard.append({'event': ev, **kw}))
            inc = engine.Incoming(events, SimpleNamespace(ask=False, dest=dest, preserve_timestamps=False))
            tok = SimpleNamespace(key='r1', folder=dest, address='fe80::1')
            inc.stored(tok, stored)
            self.assertNotIn('times', heard[-1])

            inc_on = engine.Incoming(events, SimpleNamespace(ask=False, dest=dest, preserve_timestamps=True))
            inc_on.stored(tok, stored)
            self.assertEqual(heard[-1]['times'], {'fresh.txt': {'mtime': ts}})


class DiscoverSpeedupTests(unittest.TestCase):
    def test_probe_fast_retries_warmup_remote_disconnect_without_ble_repulse(self):
        import threading
        import sender

        events = mock.Mock()
        looking = engine.Looking(events, mock.Mock(), None)
        looking.repulse_beacon = mock.Mock(return_value=True)
        peer = engine.Peer('fe80::1', 8770)
        looking._peers['p1'] = peer
        stop = threading.Event()
        calls = [
            sender.Unreachable('http:8770 Remote end closed connection without response'),
            ('My iPhone', 'iPhone'),
        ]

        def fake_identity(*_args, **_kwargs):
            nxt = calls.pop(0)
            if isinstance(nxt, Exception):
                raise nxt
            return nxt

        with mock.patch.object(sender, 'receiver_identity', side_effect=fake_identity):
            looking._probe('p1', peer, 5, stop)

        self.assertEqual(peer.name, 'My iPhone')
        looking.repulse_beacon.assert_not_called()
        events.say.assert_called_once_with('peer', id='p1', name='My iPhone', model='iPhone', address='fe80::1')

    def test_probe_refused_aligns_next_probe_past_ble_repulse_gap(self):
        import threading
        import time
        import sender

        events = mock.Mock()
        looking = engine.Looking(events, mock.Mock(), None)
        looking.repulse_beacon = mock.Mock(return_value=True)
        peer = engine.Peer('fe80::1', 8770)
        looking._peers['p1'] = peer
        stop = threading.Event()
        before = time.monotonic()

        with mock.patch.object(sender, 'receiver_identity',
                               side_effect=sender.Unreachable('tcp:8770 [WinError 10061] refused')):
            looking._probe('p1', peer, 5, stop)

        looking.repulse_beacon.assert_called_once_with('refused')
        self.assertGreaterEqual(peer.next_probe - before, engine.REPULSE_PROBE_WAIT_S - 0.1)

    def test_beacon_passes_parent_pid_env(self):
        import sender

        captured = {}

        class FakeProc:
            def __init__(self, _cmd, **kwargs):
                captured['env'] = kwargs.get('env') or {}
                self.stdout = io.StringIO('advertising\n')

            def poll(self):
                return None

            def terminate(self):
                pass

            def wait(self):
                return 0

        with mock.patch.object(sender.subprocess, 'Popen', side_effect=FakeProc):
            with sender.Beacon(script='fake-beacon.ps1') as b:
                self.assertTrue(b.on)
        self.assertEqual(captured['env'].get('WINDROP_BEACON_PARENT_PID'), str(os.getpid()))


class OutboundFileIconTests(unittest.TestCase):
    def test_ask_body_attaches_valid_file_icon_and_ignores_invalid(self):
        import sender

        item = sender.Outgoing('photo.jpg', 'photo.jpg', 1234, 0.0)
        jp2 = b'\x00\x00\x00\x0cjP  \r\n\x87\n' + b'\x00' * 32
        body = sender.ask_body('NekoPC', [item], 'TID-1', file_icon=jp2)
        self.assertEqual(body.get('FileIcon'), jp2)

        body_none = sender.ask_body('NekoPC', [item], 'TID-2')
        self.assertNotIn('FileIcon', body_none)

        body_huge = sender.ask_body('NekoPC', [item], 'TID-3', file_icon=b'\x00' * (sender.FILE_ICON_MAX_BYTES + 1))
        self.assertNotIn('FileIcon', body_huge)

    def test_engine_send_decodes_base64_icon_and_ignores_corrupt_icon(self):
        import base64

        jp2 = b'\x00\x00\x00\x0cjP  \r\n\x87\n' + b'\x01' * 32
        eng = object.__new__(engine.Engine)
        eng.scope = 5
        eng.sending = mock.Mock()

        eng.handle({'do': 'send', 'id': 's1', 'peer': 'fe80::1', 'files': ['a.jpg'],
                    'icon': base64.b64encode(jp2).decode('ascii')})
        eng.sending.start.assert_called_once_with('s1', 'fe80::1', ['a.jpg'], 5, urls=None, file_icon=jp2)

        eng.sending.reset_mock()
        eng.handle({'do': 'send', 'id': 's2', 'peer': 'fe80::1', 'files': ['a.jpg'],
                    'icon': '!!!not-valid-base64!!!'})
        eng.sending.start.assert_called_once_with('s2', 'fe80::1', ['a.jpg'], 5, urls=None, file_icon=None)

    def test_sending_run_forwards_file_icon_to_deliver_only_when_present(self):
        jp2 = b'\x00\x00\x00\x0cjP  \r\n\x87\n' + b'\x02' * 32
        events = mock.Mock()
        looking = mock.Mock()
        looking.peer.return_value = None
        looking.find.return_value = None
        sending = engine.Sending(events, SimpleNamespace(name='NekoPC'), looking, context=None)
        peer = SimpleNamespace(address='fe80::1', port=8770, name='iPhone')
        seen_kwargs = []

        def fake_deliver(address, port, scope, context, sender_name, files, watch=None, **kwargs):
            seen_kwargs.append(dict(kwargs))
            return engine.sender.SENT

        with mock.patch.object(engine.sender, 'deliver', side_effect=fake_deliver):
            w1 = engine.SendWatch(events, 's1', 100)
            w1.peer_key = 'p1'
            sending._watches['s1'] = w1
            sending._run(w1, peer, [], 1, file_icon=jp2)

            w2 = engine.SendWatch(events, 's2', 100)
            w2.peer_key = 'p1'
            sending._watches['s2'] = w2
            sending._run(w2, peer, [], 1, file_icon=None)

        self.assertEqual(seen_kwargs, [{'file_icon': jp2}, {}])


class BackgroundProbeThrottlingTests(unittest.TestCase):
    def test_pauses_background_probes_during_active_receive_and_resumes_after(self):
        events = mock.Mock()
        looking = engine.Looking(events, mock.Mock(), None)
        receiving_state = [1.5]
        looking.receiving_for = lambda: receiving_state[0]
        stop = threading.Event()
        located = {'distant_peer': ('fe80::408a:bcff:fe79:a94d', 8770)}

        started = []
        with mock.patch.object(engine.threading, 'Thread',
                               side_effect=lambda *a, **kw: mock.Mock(start=lambda: started.append(kw.get('args')))):
            looking._reconcile(located, 16, stop)
            self.assertEqual(started, [])
            self.assertIn('distant_peer', looking._peers)
            self.assertFalse(looking._peers['distant_peer'].probing)

            receiving_state[0] = None
            looking._reconcile(located, 16, stop)
            self.assertEqual(len(started), 1)
            self.assertTrue(looking._peers['distant_peer'].probing)

    def test_unreachable_peer_exponential_backoff_and_resets(self):
        events = mock.Mock()
        looking = engine.Looking(events, mock.Mock(), None)
        stop = threading.Event()
        peer = engine.Peer('fe80::408a:bcff:fe79:a94d', 8770)
        looking._peers['distant'] = peer
        now_box = [100.0]

        def run_fail_probe():
            peer.probing = True
            with mock.patch.object(engine.sender, 'receiver_identity',
                                   side_effect=engine.sender.Unreachable('tcp:8770 timed out')), \
                    mock.patch.object(engine.time, 'monotonic', side_effect=lambda: now_box[0]):
                looking._probe('distant', peer, 16, stop)
            return peer.next_probe - now_box[0]

        self.assertEqual(run_fail_probe(), 2.0)
        self.assertEqual(run_fail_probe(), 8.0)
        self.assertEqual(run_fail_probe(), 20.0)
        self.assertEqual(run_fail_probe(), 60.0)
        self.assertEqual(run_fail_probe(), 60.0)

        # Peer port change in _reconcile resets fail_count and probes immediately.
        started = []
        with mock.patch.object(engine.time, 'monotonic', side_effect=lambda: now_box[0]), \
                mock.patch.object(engine.threading, 'Thread',
                                  side_effect=lambda *a, **kw: mock.Mock(start=lambda: started.append(kw.get('args')))):
            looking._reconcile({'distant': (peer.address, 49152)}, 16, stop)
        self.assertEqual(peer.port, 49152)
        self.assertEqual(peer.fail_count, 0)
        self.assertEqual(peer.next_probe, 0.0)
        self.assertEqual(len(started), 1)

        # BLE repulse also clears fail_count for unnamed peers.
        self.assertEqual(run_fail_probe(), 2.0)
        self.assertEqual(run_fail_probe(), 8.0)
        self.assertEqual(peer.fail_count, 2)
        beacon = mock.Mock(on=True)
        beacon.repulse.return_value = True
        looking._beacon = beacon
        looking._last_repulse = 0.0
        with mock.patch.object(engine.time, 'monotonic', side_effect=lambda: now_box[0]):
            self.assertTrue(looking.repulse_beacon('refused'))
        self.assertEqual(peer.fail_count, 0)


class AbandonedAskAndPrepGraceTests(unittest.TestCase):
    def test_upload_due_120s_and_abandoned_ask_notifies_once(self):
        self.assertEqual(engine.UPLOAD_DUE_SECONDS, 120)
        events = mock.Mock()
        settings = SimpleNamespace(ask=False, dest='.', preserve_timestamps=True)
        inc = engine.Incoming(events, settings)

        acc = inc.asked(
            {'SenderComputerName': 'iPhone', 'Files': [{'FileName': 'clip.mov', 'FileSize': 4096}]},
            'fe80::1', lambda: False,
        )
        self.assertIsNotNone(acc.due_timer)
        events.say.reset_mock()

        h = receiver.Handler.__new__(receiver.Handler)
        h.server = SimpleNamespace(settings=settings, watcher=inc)
        h.accepted = acc
        with mock.patch.object(receiver.BaseHTTPRequestHandler, 'finish'):
            h.finish()

        lost = [c for c in events.say.call_args_list if c.args == ('lost',)]
        self.assertEqual(len(lost), 1)
        self.assertIn('connection lost', lost[0].kwargs.get('reason', ''))
        self.assertEqual(lost[0].kwargs.get('address'), 'fe80::1')
        # Subsequent _overdue or upload_started must be ignored (at-most-once)
        inc._overdue(acc)
        self.assertEqual(len([c for c in events.say.call_args_list if c.args == ('lost',)]), 1)
        self.assertIsNone(inc.upload_started(acc, 'tid1', 4096))

        # Link-only ask already stored must NOT fire ask_abandoned on close
        events.say.reset_mock()
        acc_link = engine.Accepted('r_link', 0)
        acc_link.links_already_stored = True
        h.accepted = acc_link
        with mock.patch.object(receiver.BaseHTTPRequestHandler, 'finish'):
            h.finish()
        self.assertEqual([c for c in events.say.call_args_list if c.args == ('lost',)], [])


class LocalAddressRotationTests(unittest.TestCase):
    def test_watch_link_same_ifindex_rotates_in_place_and_updates_browser_filter(self):
        eng = object.__new__(engine.Engine)
        eng.events = mock.Mock()
        eng.loopback = False
        eng.stopping = threading.Event()
        eng.scope = None
        eng._lock = threading.Lock()
        eng._link_poll_lock = threading.Lock()
        eng._link_current = None
        eng._next_bind = 0.0
        eng.receiving = mock.Mock()
        eng.receiving.server = None
        order = []
        eng.receiving.update_address.side_effect = lambda idx, addr: order.append(('receiving', idx, addr)) or True

        def fake_start(_index, _addr):
            eng.receiving.server = object()
            return True

        eng.receiving.start.side_effect = fake_start

        eng.looking = engine.Looking(eng.events, None, None)
        eng.looking.link = mock.Mock()
        fake_browser = mock.Mock()
        fake_browser.update_own_address.side_effect = lambda addr: order.append(('browser', addr))
        eng.looking._browser = fake_browser
        unnamed = engine.Peer('fe80::peer', 8770)
        unnamed.next_probe = 999999.0
        eng.looking._peers['fe80::peer'] = unnamed

        states = iter([
            (16, 'fe80::1111'),
            (16, 'fe80::2222'),  # same ifIndex rotation -> in-place update
            (17, 'fe80::3333'),  # different ifIndex -> full stop/restart
        ])

        def fake_found():
            nxt = next(states, None)
            if nxt is None:
                eng.stopping.set()
                return (17, 'fe80::3333')
            return nxt

        eng._found = fake_found
        with mock.patch.object(eng.stopping, 'wait', side_effect=lambda _t: eng.stopping.is_set()):
            eng._watch_link()

        eng.receiving.update_address.assert_called_once_with(16, 'fe80::2222')
        fake_browser.update_own_address.assert_called_once_with('fe80::2222')
        self.assertEqual(order, [('browser', 'fe80::2222'), ('receiving', 16, 'fe80::2222')])
        self.assertEqual(unnamed.next_probe, 0.0)
        self.assertEqual(eng.looking.addr_gen, 1)
        # Only initial up (ifIndex 16) and ifIndex change (17) emit 'link' and stop/restart;
        # the same-ifIndex rotation (fe80::1111 -> fe80::2222) did neither.
        self.assertEqual(eng.looking.link.call_args_list, [mock.call(16), mock.call(17)])
        self.assertEqual(eng.events.say.call_args_list, [mock.call('link', up=True), mock.call('link', up=True)])

    def test_sync_local_address_reconciles_rotation_synchronously(self):
        eng = object.__new__(engine.Engine)
        eng.events = mock.Mock()
        eng.loopback = False
        eng.stopping = threading.Event()
        eng._lock = threading.Lock()
        eng._link_poll_lock = threading.Lock()
        eng._link_current = (16, 'fe80::1111')
        eng._next_bind = 999.0
        eng.receiving = mock.Mock()
        order = []
        eng.receiving.update_address.side_effect = lambda idx, addr: order.append(('receiving', idx, addr)) or True
        eng.looking = engine.Looking(eng.events, None, None)
        fake_browser = mock.Mock()
        fake_browser.update_own_address.side_effect = lambda addr: order.append(('browser', addr))
        eng.looking._browser = fake_browser
        eng._found = mock.Mock(side_effect=[(16, 'fe80::2222'), (16, 'fe80::2222')])

        self.assertTrue(eng.sync_local_address())
        self.assertEqual(eng.looking.addr_gen, 1)
        eng.receiving.update_address.assert_called_once_with(16, 'fe80::2222')
        fake_browser.update_own_address.assert_called_once_with('fe80::2222')
        self.assertEqual(order, [('browser', 'fe80::2222'), ('receiving', 16, 'fe80::2222')])
        # Subsequent call with same address is a no-op (prevents false second-rotation detection).
        self.assertFalse(eng.sync_local_address())
        self.assertEqual(eng.looking.addr_gen, 1)

    def test_probe_fast_retries_local_address_rotation_without_ble_repulse(self):
        events = mock.Mock()
        looking = engine.Looking(events, mock.Mock(), None)
        looking.repulse_beacon = mock.Mock(return_value=True)
        peer = engine.Peer('fe80::peer', 8770)
        looking._peers['p1'] = peer
        stop = threading.Event()
        calls = [
            sender.Unreachable('tcp:8770 [WinError 10053] software in your host machine aborted'),
            ('Air iPhone', 'iPhone'),
        ]

        def fake_identity(*_args, **_kwargs):
            nxt = calls.pop(0)
            if isinstance(nxt, Exception):
                raise nxt
            return nxt

        with mock.patch.object(sender, 'receiver_identity', side_effect=fake_identity), \
                mock.patch.object(stop, 'wait', return_value=False) as wait_mock:
            looking._probe('p1', peer, 16, stop)

        self.assertEqual(peer.name, 'Air iPhone')
        wait_mock.assert_called_once_with(1.8)
        looking.repulse_beacon.assert_not_called()
        events.say.assert_called_once_with('peer', id='p1', name='Air iPhone', model='iPhone', address='fe80::peer')

    def test_sending_retries_rotation_past_initial_deadline_and_keeps_icon(self):
        jp2 = b'\x00\x00\x00\x0cjP  \r\n\x87\n' + b'\x03' * 32
        peer = SimpleNamespace(address='fe80::peer', port=8770, name='Air iPhone')
        events = mock.Mock()
        looking = engine.Looking(events, None, None)
        looking.peer = mock.Mock(return_value=peer)
        looking.find = mock.Mock(return_value=None)
        looking.repulse_beacon = mock.Mock(return_value=True)
        looking.keep_alive = mock.Mock()
        looking.release_hold = mock.Mock()
        sending = engine.Sending(events, SimpleNamespace(name='NekoPC'), looking, context=None)
        watch = engine.SendWatch(events, 's-rot', 100)
        watch.peer_key = 'p1'
        sending._watches['s-rot'] = watch

        clock = SimpleNamespace(now=100.0)
        seen_icons = []

        def fake_deliver(addr, port, scope, ctx, name, files, w, **kwargs):
            seen_icons.append(kwargs.get('file_icon'))
            if len(seen_icons) == 1:
                clock.now += 14.0  # past initial 12 s retry_deadline, still inside 35 s hard_deadline
                err = OSError('local address rotated')
                err.winerror = 10053
                raise err
            w.connected(SimpleNamespace(sock=None))
            w.accepted(100)
            return engine.sender.SENT

        with mock.patch.object(engine.sender, 'deliver', side_effect=fake_deliver), \
                mock.patch.object(engine.time, 'monotonic', side_effect=lambda: clock.now), \
                mock.patch.object(engine.time, 'sleep'):
            sending._run(watch, peer, [], 16, file_icon=jp2)

        self.assertEqual(seen_icons, [jp2, jp2])
        looking.repulse_beacon.assert_any_call('send_rotated')
        looking.repulse_beacon.assert_any_call('post_send')
        events.say.assert_any_call('send', id='s-rot', state=engine.sender.SENT, total=100, done=100)

    def test_sending_retries_mid_ask_rotation_abort_but_not_after_accept(self):
        peer = SimpleNamespace(address='fe80::peer', port=8770, name='Air iPhone')
        events = mock.Mock()
        looking = engine.Looking(events, None, None)
        looking.peer = mock.Mock(return_value=peer)
        looking.find = mock.Mock(return_value=None)
        looking.repulse_beacon = mock.Mock(return_value=True)
        looking.keep_alive = mock.Mock()
        looking.release_hold = mock.Mock()
        sending = engine.Sending(events, SimpleNamespace(name='NekoPC'), looking, context=None)

        # Case 1: aborted mid-/Ask (connected, not yet accepted) -> retries and succeeds.
        w1 = engine.SendWatch(events, 's-mid-ask', 100)
        w1.peer_key = 'p1'
        sending._watches['s-mid-ask'] = w1
        calls = []

        def deliver_mid_ask(addr, port, scope, ctx, name, files, w):
            calls.append(1)
            w.connected(SimpleNamespace(sock=None))
            if len(calls) == 1:
                err = ConnectionAbortedError('software in your host machine aborted')
                err.winerror = 10053
                raise err
            w.accepted(100)
            return engine.sender.SENT

        with mock.patch.object(engine.sender, 'deliver', side_effect=deliver_mid_ask), \
                mock.patch.object(engine.time, 'sleep'):
            sending._run(w1, peer, [], 16)

        self.assertEqual(len(calls), 2)
        events.say.assert_any_call('send', id='s-mid-ask', state=engine.sender.SENT, total=100, done=100)

        # Case 2: aborted AFTER accepted (mid-upload) -> must NOT retry.
        w2 = engine.SendWatch(events, 's-post-accept', 100)
        w2.peer_key = 'p1'
        sending._watches['s-post-accept'] = w2
        calls2 = []

        def deliver_post_accept(addr, port, scope, ctx, name, files, w):
            calls2.append(1)
            w.connected(SimpleNamespace(sock=None))
            w.accepted(100)
            err = ConnectionAbortedError('software in your host machine aborted')
            err.winerror = 10053
            raise err

        with mock.patch.object(engine.sender, 'deliver', side_effect=deliver_post_accept), \
                mock.patch.object(engine.time, 'sleep'):
            sending._run(w2, peer, [], 16)

        self.assertEqual(len(calls2), 1)
        events.say.assert_any_call(
            'send', id='s-post-accept', state='failed', total=100, reason='broken',
            detail='software in your host machine aborted',
        )


class UploadKeepaliveAndDisconnectTests(unittest.TestCase):
    def test_upload_enables_keepalive_tight_timeout_and_clean_disconnect(self):
        import errno
        import socket
        import ssl

        self.assertEqual(transfer.READ_IDLE_TIMEOUT_SECONDS, 120)
        self.assertEqual(transfer.UPLOAD_READ_IDLE_TIMEOUT_SECONDS, 45)

        fake_sock = mock.Mock()
        ioctls = []
        timeouts = []
        fake_sock.ioctl.side_effect = lambda cmd, vals: ioctls.append((cmd, vals))
        fake_sock.settimeout.side_effect = lambda t: timeouts.append(t)

        handler = receiver.Handler.__new__(receiver.Handler)
        handler.path = '/Upload'
        handler.client_address = ('fe80::1', 50000, 0, 16)
        handler.headers = {
            'Content-Type': 'application/x-dvzip',
            'Transfer-Encoding': 'chunked',
            'TransferID': 'T-TEST-10053',
            'TotalBytes': '31163825',
        }
        handler.request = fake_sock
        handler.rfile = mock.Mock()
        handler.close_connection = False
        handler.accepted = object()
        handler.reject = mock.Mock()
        handler.send_response_only = mock.Mock()
        handler.end_headers = mock.Mock()

        watcher = mock.Mock()
        watcher.bind_abort = None
        watcher.upload_started.return_value = SimpleNamespace(cancelled=False)
        with tempfile.TemporaryDirectory() as tmp:
            handler.server = SimpleNamespace(
                settings=SimpleNamespace(dest=tmp, max_receive_percent=30),
                watcher=watcher,
            )
            err_10053 = ConnectionAbortedError(10053, 'Software caused connection abort')
            with mock.patch.object(handler, 'receive_archive', side_effect=err_10053):
                handler.handle_upload()

        if hasattr(socket, 'SIO_KEEPALIVE_VALS'):
            self.assertEqual(
                ioctls,
                [(socket.SIO_KEEPALIVE_VALS, (1, 5000, 1500)),
                 (socket.SIO_KEEPALIVE_VALS, (0, 0, 0))],
            )
        self.assertEqual(timeouts[0], 45)
        self.assertEqual(timeouts[-1], 120)

        # Lowering READ_IDLE_TIMEOUT_SECONDS (e.g. in tests) must still bound upload idle timeout.
        timeouts.clear()
        handler.close_connection = False
        handler.accepted = object()
        with tempfile.TemporaryDirectory() as tmp, \
                mock.patch.object(transfer, 'READ_IDLE_TIMEOUT_SECONDS', 1):
            handler.server = SimpleNamespace(
                settings=SimpleNamespace(dest=tmp, max_receive_percent=30),
                watcher=watcher,
            )
            with mock.patch.object(handler, 'receive_archive', side_effect=err_10053):
                handler.handle_upload()
        self.assertEqual(timeouts[0], 1)
        self.assertEqual(timeouts[-1], 1)
        watcher.upload_failed.reset_mock()
        handler.close_connection = False
        handler.accepted = object()
        with tempfile.TemporaryDirectory() as tmp:
            handler.server = SimpleNamespace(
                settings=SimpleNamespace(dest=tmp, max_receive_percent=30),
                watcher=watcher,
            )
            with mock.patch.object(handler, 'receive_archive', side_effect=err_10053):
                handler.handle_upload()
        handler.reject.assert_not_called()
        self.assertTrue(handler.close_connection)
        watcher.upload_failed.assert_called_once()
        fail_reason = watcher.upload_failed.call_args.args[1]
        self.assertIn('connection lost', fail_reason)
        self.assertNotIn('storage failed', fail_reason)

        # Windows keepalive drop raises plain OSError(winerror=10052 WSAENETRESET)
        # (not ConnectionError in Python 3.12); ssl.SSLError must also report clean disconnect.
        err_10052 = OSError(0, 'Connection broken due to keep-alive activity detecting a failure')
        err_10052.winerror = 10052
        for net_err in (err_10052, ssl.SSLError('unexpected record during read')):
            with self.subTest(err=type(net_err).__name__):
                handler.reject.reset_mock()
                watcher.upload_failed.reset_mock()
                handler.close_connection = False
                handler.accepted = object()
                with tempfile.TemporaryDirectory() as tmp:
                    handler.server = SimpleNamespace(
                        settings=SimpleNamespace(dest=tmp, max_receive_percent=30),
                        watcher=watcher,
                    )
                    with mock.patch.object(handler, 'receive_archive', side_effect=net_err):
                        handler.handle_upload()
                handler.reject.assert_not_called()
                self.assertTrue(handler.close_connection)
                watcher.upload_failed.assert_called_once()
                self.assertIn('connection lost', watcher.upload_failed.call_args.args[1])
                self.assertNotIn('storage failed', watcher.upload_failed.call_args.args[1])

        # Local cancellation still takes precedence over socket disconnect errors.
        handler.reject.reset_mock()
        watcher.upload_failed.reset_mock()
        handler.close_connection = False
        handler.accepted = object()
        watcher.upload_started.return_value = SimpleNamespace(cancelled=True)
        with tempfile.TemporaryDirectory() as tmp:
            handler.server = SimpleNamespace(
                settings=SimpleNamespace(dest=tmp, max_receive_percent=30),
                watcher=watcher,
            )
            with mock.patch.object(handler, 'receive_archive', side_effect=err_10053):
                handler.handle_upload()
        handler.reject.assert_not_called()
        watcher.upload_failed.assert_called_once()
        self.assertEqual(watcher.upload_failed.call_args.args[1], 'cancelled')

        # Genuine disk error (ENOSPC) must STILL report HTTP 507 storage failed.
        handler.reject.reset_mock()
        watcher.upload_failed.reset_mock()
        handler.close_connection = False
        handler.accepted = object()
        watcher.upload_started.return_value = SimpleNamespace(cancelled=False)
        with tempfile.TemporaryDirectory() as tmp:
            handler.server = SimpleNamespace(
                settings=SimpleNamespace(dest=tmp, max_receive_percent=30),
                watcher=watcher,
            )
            with mock.patch.object(handler, 'receive_archive',
                                   side_effect=OSError(errno.ENOSPC, 'No space left on device')):
                handler.handle_upload()
        handler.reject.assert_called_once()
        self.assertEqual(handler.reject.call_args.args[0], 507)
        self.assertIn('storage failed', watcher.upload_failed.call_args.args[1])

    def test_sender_connection_enables_tcp_keepalive(self):
        import socket

        fake_sock = mock.Mock()
        fake_ctx = mock.Mock()
        fake_ctx.wrap_socket.return_value = fake_sock
        conn = sender.Connection('fe80::1', 8770, 16, fake_ctx, 6)
        with mock.patch.object(sender.socket, 'socket', return_value=fake_sock):
            conn.connect()
        if hasattr(socket, 'SIO_KEEPALIVE_VALS'):
            fake_sock.ioctl.assert_called_with(socket.SIO_KEEPALIVE_VALS, (1, 8000, 2000))


class HiddenWindowInboundGuardTests(unittest.TestCase):
    def test_repeated_mdns_queries_while_idle_reannounce_and_probe(self):
        events = mock.Mock()
        args = SimpleNamespace(
            name='NekoPC', model='MacBookPro18,3', dest='.', ask=False,
            port=8771, flags=0x3fb, max_receive_percent=30,
            iface='awdl0', loopback=False, keys='.', peer=[],
        )
        with mock.patch.object(engine.receiver, 'tls_context', return_value=mock.Mock()), \
                mock.patch.object(engine.sender, 'client_context', return_value=mock.Mock()):
            eng = engine.Engine(args, events)

        eng.settings.interface_index = 16
        ann = mock.Mock()
        eng.receiving.announcer = ann
        eng.receiving.sync_local_address = mock.Mock(return_value=True)
        iphone_ip = 'fe80::4ca6:2cff:fe07:8530'
        iphone_ip_full = 'FE80:0000:0000:0000:4CA6:2CFF:FE07:8530%16'
        asked = {('_airdrop._tcp.local', mdns.TYPE_PTR)}
        now_box = [200.0]

        probed = []
        with mock.patch.object(engine.time, 'monotonic', side_effect=lambda: now_box[0]), \
                mock.patch.object(engine.threading, 'Thread',
                                  side_effect=lambda *a, **kw: mock.Mock(start=lambda: probed.append(kw.get('args')))):
            # Sub-0.30 s mDNSResponder burst must NOT fire re-announce or probe.
            eng.receiving._on_mdns_query(iphone_ip, asked)
            now_box[0] = 200.02
            eng.receiving._on_mdns_query(iphone_ip, asked)
            now_box[0] = 200.20
            eng.receiving._on_mdns_query(iphone_ip, asked)
            self.assertEqual(ann.schedule_reannounce.call_count, 0)
            self.assertEqual(probed, [])

            # Repeat query at +0.39 s while Looking is OFF -> BOTH staggered multicast+unicast
            # re-announce and bounded unicast TCP probe fire.
            now_box[0] = 200.39
            eng.receiving._on_mdns_query(iphone_ip, asked)
            ann.schedule_reannounce.assert_called_once_with(
                0.13, unicast_target=(iphone_ip, mdns.PORT, 0, 16))
            self.assertEqual(len(probed), 1)
            self.assertEqual(probed[0][:2], (iphone_ip, 16))

            # Per-peer reannounce cooldown must not starve a second peer.
            neighbor_ip = 'fe80::408a:bcff:fe79:a94d'
            now_box[0] = 200.50
            eng.receiving._on_mdns_query(neighbor_ip, asked)
            now_box[0] = 201.00
            eng.receiving._on_mdns_query(neighbor_ip, asked)
            self.assertEqual(ann.schedule_reannounce.call_count, 2)
            self.assertEqual(ann.schedule_reannounce.call_args.kwargs['unicast_target'],
                             (neighbor_ip, mdns.PORT, 0, 16))
            eng.receiving._bh_probing.clear()
            probed.pop()

            # 15 s per-peer probe cooldown blocks immediate repeat.
            now_box[0] = 204.0
            eng.receiving._on_mdns_query(iphone_ip, asked)
            self.assertEqual(len(probed), 1)

            # Healthy inbound /Discover clears stale probe cooldown so a subsequent
            # lock/unlock black hole heals immediately after the 10 s fresh window.
            now_box[0] = 206.0
            eng.incoming.discovered(iphone_ip_full)
            self.assertNotIn(iphone_ip, eng.receiving._last_bh_probe)
            now_box[0] = 207.0
            eng.receiving._on_mdns_query(iphone_ip, asked)
            now_box[0] = 208.2
            eng.receiving._on_mdns_query(iphone_ip, asked)
            self.assertEqual(len(probed), 1)

            now_box[0] = 217.0
            eng.receiving._on_mdns_query(iphone_ip, asked)
            now_box[0] = 218.05
            eng.receiving._on_mdns_query(iphone_ip, asked)
            self.assertEqual(len(probed), 2)
            eng.receiving._bh_probing.clear()

            # Pending /Ask and active outbound send suppress inbound guard.
            now_box[0] = 280.0
            eng.incoming._waiting['r1'] = {'made': mock.Mock(), 'accept': False}
            eng.receiving._on_mdns_query('fe80::1', asked)
            now_box[0] = 281.2
            eng.receiving._on_mdns_query('fe80::1', asked)
            self.assertEqual(len(probed), 2)
            eng.incoming._waiting.clear()

            now_box[0] = 290.0
            eng.sending._watches['s1'] = mock.Mock()
            eng.receiving._on_mdns_query('fe80::2', asked)
            now_box[0] = 291.2
            eng.receiving._on_mdns_query('fe80::2', asked)
            self.assertEqual(len(probed), 2)
            eng.sending._watches.clear()

            # Concurrent cap of 2 probes blocks a 3rd simultaneous peer.
            now_box[0] = 300.0
            for peer_n in ('fe80::a', 'fe80::b', 'fe80::c'):
                eng.receiving._on_mdns_query(peer_n, asked)
            now_box[0] = 301.2
            for peer_n in ('fe80::a', 'fe80::b', 'fe80::c'):
                eng.receiving._on_mdns_query(peer_n, asked)
            self.assertEqual(len(probed), 4)
            self.assertEqual(eng.receiving._bh_probing, {'fe80::a', 'fe80::b'})
            eng.receiving._bh_probing.clear()

            # Looking ON skips hidden-window probe.
            now_box[0] = 350.0
            eng.looking.wanted.set()
            eng.receiving._on_mdns_query(iphone_ip, asked)
            now_box[0] = 351.2
            eng.receiving._on_mdns_query(iphone_ip, asked)
            self.assertEqual(len(probed), 4)

        # Rotation error during probe triggers sync_local_address + +0.45 s multicast+unicast re-announce.
        eng.looking.wanted.clear()
        ann.schedule_reannounce.reset_mock()
        err_10053 = OSError(10053, 'Software caused connection abort')
        err_10053.winerror = 10053
        fake_sock = mock.Mock()
        fake_sock.connect.side_effect = err_10053
        eng.receiving._bh_probing.add(iphone_ip)
        with mock.patch.object(engine.socket, 'socket', return_value=fake_sock):
            eng.receiving._probe_inbound_blackhole(iphone_ip, 16)
        fake_sock.settimeout.assert_called_once_with(engine.INBOUND_BH_PROBE_TIMEOUT_S)
        eng.receiving.sync_local_address.assert_called_once()
        ann.schedule_reannounce.assert_called_once_with(
            0.45, unicast_target=(iphone_ip, mdns.PORT, 0, 16))
        self.assertNotIn(iphone_ip, eng.receiving._bh_probing)

        # Stale probe from before Receiving.stop() cannot touch a restarted Announcer.
        old_stop_ev = eng.receiving._inbound_stop
        old_ann = ann
        eng.receiving.stop()
        new_ann = mock.Mock()
        eng.receiving.announcer = new_ann
        eng.receiving._inbound_stop = threading.Event()
        eng.receiving.sync_local_address.reset_mock()
        fake_sock2 = mock.Mock()
        fake_sock2.connect.side_effect = err_10053
        eng.receiving._bh_probing.add(iphone_ip)
        with mock.patch.object(engine.socket, 'socket', return_value=fake_sock2):
            eng.receiving._probe_inbound_blackhole(iphone_ip, 16, old_stop_ev, old_ann)
        eng.receiving.sync_local_address.assert_not_called()
        new_ann.schedule_reannounce.assert_not_called()

        # Overlapping schedule_reannounce(..., unicast_target=peer) + update_address()
        # preserves pending unicast target, and stop() blocks all post-goodbye sends.
        ann_sock = mock.Mock()
        svc = mdns.Service('_airdrop._tcp.local', 'aabbccddeeff', 'aabbccddeeff.local',
                           'fe80::1111:11ff:fe11:1111', 8771, 'flags=1019')
        with mock.patch.object(mdns, 'open_socket', return_value=ann_sock):
            real_ann = mdns.Announcer(svc, 16)
        real_ann.schedule_reannounce(10.0, unicast_target=(iphone_ip, mdns.PORT, 0, 16))
        real_ann.update_address('fe80::2222:22ff:fe22:2222')
        self.assertIn((iphone_ip, mdns.PORT, 0, 16), real_ann._pending_unicast)
        ann_sock.sendto.reset_mock()
        real_ann.announce_now()
        targets = [c.args[1] for c in ann_sock.sendto.call_args_list]
        self.assertEqual(targets, [(iphone_ip, mdns.PORT, 0, 16), (mdns.GROUP, mdns.PORT, 0, 16)])
        self.assertEqual(real_ann._pending_unicast, set())
        real_ann.stop()
        self.assertTrue(real_ann._closed)
        ann_sock.close.assert_called_once()
        sends_after_stop = ann_sock.sendto.call_count
        real_ann.announce_now(unicast_target=(iphone_ip, mdns.PORT, 0, 16))
        real_ann.update_address('fe80::3333:33ff:fe33:3333')
        real_ann._send(svc.response())
        self.assertEqual(ann_sock.sendto.call_count, sends_after_stop)


if __name__ == '__main__':
    unittest.main()
