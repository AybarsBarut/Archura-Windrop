# SPDX-License-Identifier: GPL-3.0-only
"""windrop's stand-in for anDrop's network_routes (which parses macOS ifconfig).

The bridge serves exactly one adapter, chosen by the client (windrop's own
Wi-Fi adapter in Concurrent mode). anDrop expects that LAN under the name en0.
"""
import ipaddress
import os
from dataclasses import dataclass


@dataclass(frozen=True)
class LANAddress:
    interface: str
    address: str
    network: ipaddress.IPv4Network


def private_ipv4(value):
    try:
        ip = ipaddress.ip_address(value)
        return ip.version == 4 and ip.is_private and not (ip.is_loopback or ip.is_unspecified or ip.is_multicast or ip.is_reserved)
    except (ValueError, TypeError):
        return False


def interfaces():
    address = os.environ.get('WINDROP_HUAWEI_ADDRESS', '')
    network = os.environ.get('WINDROP_HUAWEI_NETWORK', '')
    if not private_ipv4(address):
        return []
    try:
        net = ipaddress.IPv4Network(network or f'{address}/24', strict=False)
    except ValueError:
        return []
    if ipaddress.ip_address(address) not in net:
        return []
    return [LANAddress('en0', address, net)]
