# SPDX-License-Identifier: MIT
"""Packet tests for the patched IPv6-only AWDL mDNS responder (#51)."""

import ipaddress
import itertools
from pathlib import Path
import struct
import sys
import threading
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(sys.argv.pop(1)).resolve()))
import mdns


HOST = '0a1b2c3d4e5f.local'
ADDRESS = ipaddress.IPv6Address('fe80::5000:5eff:fe00:5301')
SERVICE = mdns.Service('_airdrop._tcp.local', '0a1b2c3d4e5f', HOST, ADDRESS, 8770,
                       'flags=1019')


def sections(packet):
    _, flags, nq, na, ns, nr = struct.unpack_from('!6H', packet)
    assert (flags, nq, ns) == (0x8400, 0, 0)
    offset = 12
    records = []
    for _ in range(na + nr):
        name, offset = mdns.decode_name(packet, offset)
        rtype, rclass, ttl, length = struct.unpack_from('!HHIH', packet, offset)
        offset += 10
        records.append((name, rtype, rclass, ttl, packet[offset:offset + length]))
        offset += length
    assert offset == len(packet)
    return records[:na], records[na:]


class AddressQueries(unittest.TestCase):
    def assert_nsec(self, record):
        self.assertEqual(record[:4], (HOST, 47, 0x8001, 120))
        name, offset = mdns.decode_name(record[4], 0)
        self.assertEqual(name, HOST)
        # Window 0, four bytes, only the AAAA bit (28). No A or NSEC bit.
        self.assertEqual(record[4][offset:], bytes.fromhex('00 04 00 00 00 08'))

    def test_a_query_answers_no_a_with_reachable_ipv6_additional(self):
        answers, additional = sections(SERVICE.address_response({1}))
        self.assertEqual(len(answers), 1)
        self.assert_nsec(answers[0])
        self.assertEqual(additional, [(HOST, 28, 0x8001, 120, ADDRESS.packed)])

    def test_aaaa_query_answers_aaaa_with_negative_additional(self):
        answers, additional = sections(SERVICE.address_response({28}))
        self.assertEqual(answers, [(HOST, 28, 0x8001, 120, ADDRESS.packed)])
        self.assertEqual(len(additional), 1)
        self.assert_nsec(additional[0])

    def test_combined_query_answers_both(self):
        answers, additional = sections(SERVICE.address_response({1, 28}))
        self.assertEqual([record[1] for record in answers], [28, 47])
        self.assert_nsec(answers[1])
        self.assertEqual(additional, [])

    def test_ipv6_only_announcement_and_goodbye(self):
        for alive in (True, False):
            answers, additional = sections(SERVICE.response(alive=alive))
            self.assertEqual([record[1] for record in answers], [12, 33, 16, 28, 47])
            self.assertEqual(additional, [])
            self.assertTrue(all(bool(record[3]) == alive for record in answers))
            if alive:
                self.assert_nsec(answers[-1])

    def test_typed_query_handles_case_qu_and_truncation(self):
        packet = mdns.query([(HOST.upper(), 1), (HOST, 28)])
        qu = packet[:-2] + b'\x80\x01'
        self.assertEqual(mdns.questions_in(qu), {(HOST, 1), (HOST, 28)})
        self.assertEqual(mdns.questions_in(qu[:-1]), set())
        self.assertEqual(mdns.questions_in(SERVICE.response()), set())

    def test_address_replies_do_not_replace_periodic_service_announcements(self):
        announcer = mdns.Announcer.__new__(mdns.Announcer)
        announcer.service = SERVICE
        announcer.stopping = threading.Event()
        sent = []
        announcer._send = sent.append

        def asked():
            if len(sent) == 1:
                return {(HOST, 1)}
            announcer.stopping.set()
            return set()

        announcer._asked = asked
        with patch.object(mdns.time, 'monotonic', side_effect=[0, 0.1, 2.05, 2.1]):
            announcer._run()
        self.assertEqual(sent, [SERVICE.response(), SERVICE.address_response({1}),
                                SERVICE.response()])

    def test_qu_query_sends_unicast_and_multicast_reply(self):
        packet = mdns.query([(HOST, 28)])
        qu = packet[:-2] + b'\x80\x01'
        qs, any_qu = mdns.questions_in_with_qu(qu)
        self.assertEqual(qs, {(HOST, 28)})
        self.assertTrue(any_qu)
        _, no_qu = mdns.questions_in_with_qu(packet)
        self.assertFalse(no_qu)

        announcer = mdns.Announcer.__new__(mdns.Announcer)
        announcer.service = SERVICE
        announcer.interface_index = 7
        announcer.stopping = threading.Event()
        mcast, ucast = [], []
        announcer._send = mcast.append
        announcer._send_to = lambda pkt, target: ucast.append((pkt, target))

        def asked():
            if len(mcast) == 1:
                announcer._last_qu_sender = ('fe80::1', 5353, 0, 7)
                return {('_airdrop._tcp.local', 12)}
            announcer.stopping.set()
            return set()

        announcer._asked = asked
        with patch.object(mdns.time, 'monotonic', side_effect=[0, 0.1, 0.2, 0.3]):
            announcer._run()
        self.assertEqual(len(ucast), 1)
        self.assertEqual(ucast[0], (SERVICE.response(), ('fe80::1', 5353, 0, 7)))
        self.assertEqual(mcast, [SERVICE.response(), SERVICE.response()])


class QueryBursts(unittest.TestCase):
    def replies(self, queries, tick=0.001):
        incoming = []
        for name, rtype, source, qu in queries:
            packet = mdns.query([(name, rtype)])
            if qu:
                packet = packet[:-2] + b'\x80\x01'
            sender = (source, mdns.PORT, 0, 7) if isinstance(source, str) else source
            incoming.append((packet, sender))

        with patch.object(mdns, 'open_socket') as open_socket:
            announcer = mdns.Announcer(SERVICE, 7)
            socket = open_socket.return_value

            def receive(_):
                if incoming:
                    return incoming.pop(0)
                announcer.stopping.set()
                raise TimeoutError()

            socket.recvfrom.side_effect = receive
            with patch.object(mdns.time, 'monotonic', side_effect=itertools.count(0, tick)):
                announcer._run()
            return [call.args for call in socket.sendto.call_args_list]

    def unicast_targets(self, queries):
        multicast = (mdns.GROUP, mdns.PORT, 0, 7)
        return [(packet, target[0]) for packet, target in self.replies(queries) if target != multicast]

    def test_multicast_question_does_not_suppress_another_peers_qu_reply(self):
        replies = self.unicast_targets([
            (SERVICE.type_name, mdns.TYPE_PTR, 'fe80::2', False),
            (SERVICE.instance_name, mdns.TYPE_SRV, 'fe80::3', True),
        ])
        self.assertEqual(replies, [(SERVICE.response(), 'fe80::3')])

    def test_qu_suppression_keeps_unique_records_and_peers(self):
        replies = self.unicast_targets([
            (SERVICE.instance_name, mdns.TYPE_SRV, 'fe80::2', True),
            (HOST, mdns.TYPE_AAAA, 'fe80::2', True),
            (HOST, mdns.TYPE_AAAA, 'fe80::2', True),
            (HOST, mdns.TYPE_AAAA, 'fe80::3', True),
        ])
        address_reply = SERVICE.address_response({mdns.TYPE_AAAA})
        self.assertEqual(replies, [(SERVICE.response(), 'fe80::2'),
                                   (address_reply, 'fe80::2'), (address_reply, 'fe80::3')])

    def test_socket_sets_mdns_hop_limit_for_unicast_and_multicast(self):
        with patch.object(mdns.socket, 'socket') as create:
            mdns.open_socket(7)
        options = [call.args for call in create.return_value.setsockopt.call_args_list]
        for kind in (mdns.socket.IPV6_MULTICAST_HOPS, mdns.socket.IPV6_UNICAST_HOPS):
            self.assertIn((mdns.socket.IPPROTO_IPV6, kind, 255), options)

    def test_membership_and_announcements_use_only_scoped_ipv6(self):
        with patch.object(mdns.socket, 'socket') as create:
            mdns.open_socket(7)
        create.assert_called_once_with(mdns.socket.AF_INET6, mdns.socket.SOCK_DGRAM)
        sock = create.return_value
        sock.bind.assert_called_once_with(('::', 5353))
        sock.setsockopt.assert_any_call(mdns.socket.IPPROTO_IPV6, mdns.socket.IPV6_V6ONLY, 1)
        groups = [value for (level, opt, value), _ in sock.setsockopt.call_args_list
                  if level == mdns.socket.IPPROTO_IPV6 and opt == mdns.socket.IPV6_JOIN_GROUP]
        self.assertEqual(groups, [ipaddress.IPv6Address('ff02::fb').packed + struct.pack('@I', 7)])
        replies = self.replies([(SERVICE.type_name, mdns.TYPE_PTR, 'fe80::2', False)])
        self.assertEqual({target for _, target in replies}, {('ff02::fb', 5353, 0, 7)})

    def test_qu_caches_per_source_port_and_only_responds_on_its_interface(self):
        def question(port, interface):
            return HOST, mdns.TYPE_AAAA, ('fe80::2', port, 0, interface), True

        queries = [question(5353, 9), question(40000, 7), question(40001, 7), question(40000, 7)]
        targets = [target for _, target in self.replies(queries) if target[0] != mdns.GROUP]
        self.assertEqual(targets, [('fe80::2', 40000, 0, 7), ('fe80::2', 40001, 0, 7)])

    def test_qu_cache_expires_and_starts_empty_on_reopen(self):
        question = (HOST, mdns.TYPE_AAAA, 'fe80::2', True)
        for _ in range(2):
            replies = self.replies([question, question], tick=mdns.MIN_REPLY_GAP_S)
            targets = [target for _, target in replies if target[0] == 'fe80::2']
            self.assertEqual(targets, [('fe80::2', 5353, 0, 7)] * 2)

    def test_query_burst_cache_is_bounded(self):
        queries = [(HOST, mdns.TYPE_AAAA, f'fe80::{i:x}', True) for i in range(1, 67)]
        replies = self.replies(queries, tick=0.00001)
        self.assertEqual(len([target for _, target in replies if target[0] != mdns.GROUP]), 64)


class SelfLoopbackFilter(unittest.TestCase):
    def test_announcer_ignores_queries_from_own_address(self):
        own_variants = [
            str(ADDRESS),
            f'{ADDRESS}%7',
            f'{ADDRESS.exploded.upper()}%7',
        ]
        incoming = []
        for src in own_variants:
            pkt = mdns.query([(SERVICE.type_name, mdns.TYPE_PTR)])
            incoming.append((pkt, (src, mdns.PORT, 0, 7)))
            qu_pkt = pkt[:-2] + b'\x80\x01'
            incoming.append((qu_pkt, (src, mdns.PORT, 0, 7)))
        peer_qu = mdns.query([(SERVICE.type_name, mdns.TYPE_PTR)])[:-2] + b'\x80\x01'
        incoming.append((peer_qu, ('fe80::2%7', mdns.PORT, 0, 7)))

        with patch.object(mdns, 'open_socket') as open_socket:
            announcer = mdns.Announcer(SERVICE, 7)
            sock = open_socket.return_value

            def receive(_):
                if incoming:
                    return incoming.pop(0)
                announcer.stopping.set()
                raise TimeoutError()

            sock.recvfrom.side_effect = receive
            with patch.object(mdns.time, 'monotonic', side_effect=itertools.count(0, 0.01)):
                announcer._run()
            sent = [call.args for call in sock.sendto.call_args_list]

        # 1 initial periodic announcement + 1 unicast & 1 multicast reply for fe80::2;
        # none of the 6 self-originated queries should trigger replies.
        unicast = [target for _, target in sent if target[0] != mdns.GROUP]
        multicast = [target for _, target in sent if target[0] == mdns.GROUP]
        self.assertEqual(unicast, [('fe80::2%7', mdns.PORT, 0, 7)])
        self.assertEqual(len(multicast), 2)

    def test_browser_ignores_responses_from_own_address(self):
        peer_service = mdns.Service('_airdrop._tcp.local', '112233445566',
                                    '112233445566.local', 'fe80::2', 8771, 'flags=1019')
        incoming = [
            (SERVICE.response(), (f'{ADDRESS}%7', mdns.PORT, 0, 7)),
            (SERVICE.response(), (ADDRESS.exploded.upper(), mdns.PORT, 0, 7)),
            (peer_service.response(), ('fe80::2%7', mdns.PORT, 0, 7)),
        ]
        with patch.object(mdns, 'open_socket') as open_socket, \
                patch.object(mdns.netif, 'link_local_address', return_value=str(ADDRESS)):
            browser = mdns.Browser('_airdrop._tcp.local', 7)
            sock = open_socket.return_value
            sock.recvfrom.side_effect = lambda _: incoming.pop(0)

            self.assertEqual(browser.poll(), {})
            self.assertEqual(browser.heard, 0)
            self.assertEqual(browser.poll(), {})
            self.assertEqual(browser.heard, 0)

            located = browser.poll()
            self.assertEqual(browser.heard, 1)
            self.assertEqual(located, {peer_service.instance_name: ('fe80::2', 8771)})

    def test_browser_handles_missing_own_address(self):
        peer_service = mdns.Service('_airdrop._tcp.local', '112233445566',
                                    '112233445566.local', 'fe80::2', 8771, 'flags=1019')
        with patch.object(mdns, 'open_socket') as open_socket, \
                patch.object(mdns.netif, 'link_local_address', return_value=None):
            browser = mdns.Browser('_airdrop._tcp.local', 7)
            sock = open_socket.return_value
            sock.recvfrom.return_value = (peer_service.response(), ('fe80::2%7', mdns.PORT, 0, 7))
            located = browser.poll()
            self.assertEqual(browser.heard, 1)
            self.assertEqual(located, {peer_service.instance_name: ('fe80::2', 8771)})

    def test_announcer_update_address_rotates_aaaa_and_self_filter(self):
        svc = mdns.Service('_airdrop._tcp.local', '0a1b2c3d4e5f', HOST, ADDRESS, 8770, 'flags=1019')
        new_addr = ipaddress.IPv6Address('fe80::7ccc:11ff:fe22:3344')
        with patch.object(mdns, 'open_socket') as open_socket:
            announcer = mdns.Announcer(svc, 7)
            self.addCleanup(announcer.stop)
            sock = open_socket.return_value
            announcer._mdns_retry_at = 999999.0  # transient backoff cleared on confirmed new IPv6
            announcer.update_address(f'{new_addr}%7')

            self.assertEqual(svc.address, new_addr)
            self.assertIsNone(announcer._mdns_retry_at)
            self.assertEqual(sock.sendto.call_count, 1)
            sent_pkt, sent_target = sock.sendto.call_args.args
            self.assertEqual(sent_target, (mdns.GROUP, mdns.PORT, 0, 7))
            answers, _ = sections(sent_pkt)
            aaaa = [rec for rec in answers if rec[1] == mdns.TYPE_AAAA]
            self.assertEqual(aaaa, [(HOST, mdns.TYPE_AAAA, mdns.CLASS_IN | mdns.CACHE_FLUSH,
                                     mdns.TTL_HOST, new_addr.packed)])

            # After rotation, queries from the NEW own IPv6 must be ignored as self-loopback.
            sock.recvfrom.return_value = (
                mdns.query([(svc.type_name, mdns.TYPE_PTR)]),
                (f'{new_addr}%7', mdns.PORT, 0, 7),
            )
            self.assertFalse(announcer._asked())

    def test_browser_update_own_address_filters_rotated_self_loopback(self):
        rotated_addr = ipaddress.IPv6Address('fe80::7ccc:11ff:fe22:3344')
        rotated_self = mdns.Service('_airdrop._tcp.local', '0a1b2c3d4e5f', HOST,
                                    rotated_addr, 8771, 'flags=1019')
        peer_service = mdns.Service('_airdrop._tcp.local', '112233445566',
                                    '112233445566.local', 'fe80::2', 8771, 'flags=1019')
        incoming = [
            (rotated_self.response(), (f'{rotated_addr}%7', mdns.PORT, 0, 7)),
            (peer_service.response(), ('fe80::2%7', mdns.PORT, 0, 7)),
        ]
        with patch.object(mdns, 'open_socket') as open_socket, \
                patch.object(mdns.netif, 'link_local_address', return_value=str(ADDRESS)):
            browser = mdns.Browser('_airdrop._tcp.local', 7)
            browser.update_own_address(f'{rotated_addr}%7')
            sock = open_socket.return_value
            sock.recvfrom.side_effect = lambda _: incoming.pop(0)

            self.assertEqual(browser.poll(), {})
            self.assertEqual(browser.heard, 0)
            located = browser.poll()
            self.assertEqual(browser.heard, 1)
            self.assertEqual(located, {peer_service.instance_name: ('fe80::2', 8771)})

    def test_browser_update_own_address_purges_pre_sync_self_loopback(self):
        rotated_addr = ipaddress.IPv6Address('fe80::7ccc:11ff:fe22:3344')
        peer_service = mdns.Service('_airdrop._tcp.local', '112233445566',
                                    '112233445566.local', 'fe80::2', 8771, 'flags=1019')
        # Before Engine detects the IPv6 swap, Announcer's periodic packet goes out
        # from the new source IPv6 while carrying the old AAAA record.
        incoming = [
            (SERVICE.response(), (f'{rotated_addr}%7', mdns.PORT, 0, 7)),
            (peer_service.response(), ('fe80::2%7', mdns.PORT, 0, 7)),
        ]
        with patch.object(mdns, 'open_socket') as open_socket, \
                patch.object(mdns.netif, 'link_local_address', return_value=str(ADDRESS)):
            browser = mdns.Browser('_airdrop._tcp.local', 7)
            sock = open_socket.return_value

            def recv(_):
                if incoming:
                    return incoming.pop(0)
                raise TimeoutError()

            sock.recvfrom.side_effect = recv
            self.assertIn(SERVICE.instance_name, browser.poll())
            self.assertIn(peer_service.instance_name, browser.poll())
            # Once Engine rotates the self-filter, the pre-sync ghost self-entry is purged
            # while the real remote peer stays untouched.
            browser.update_own_address(f'{rotated_addr}%7')
            located = browser.poll()
            self.assertEqual(located, {peer_service.instance_name: ('fe80::2', 8771)})


if __name__ == '__main__':
    unittest.main()
