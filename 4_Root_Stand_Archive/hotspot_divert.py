#!/usr/bin/env python3
"""
hotspot_divert.py — L3/WFP WinDivert interceptor scoped strictly to Windows Mobile Hotspot (192.168.137.0/24).
Never touches the laptop's primary Wi-Fi interface (192.168.0.x).

Features:
1. Intercepts UDP/53 DNS queries from 192.168.137.2-254 on BOTH:
   - Layer.NETWORK (queries to 192.168.137.1:53 / ICS DNS)
   - Layer.NETWORK_FORWARD (queries bypassing DHCP DNS to 77.88.8.x, 8.8.8.8, etc.)
   For quasar.yandex.net / quasar.yandex.ru / scbh.yandex.net:
   - A (type 1) -> replies immediately with 192.168.137.1 (TTL 30)
   - AAAA / other -> replies immediately with NODATA
   All other domains pass through untouched.
2. Redirects HTTP port 80 destined to 192.168.137.1 from hotspot clients to 192.168.137.1:18080
   (so local nginx on 0.0.0.0:80 is never touched).
3. Redirects hardcoded Yandex quasar HTTPS IPs (93.158.134.32, 213.180.193.*, 213.180.204.80)
   from hotspot clients to local 192.168.137.1:443 via bidirectional NAT on NETWORK/NETWORK_FORWARD.
"""

import socket
import struct
import sys
import threading
import time
import pydivert
from pydivert.consts import Layer, Direction

HOTSPOT_GW = "192.168.137.1"
LOCAL_HTTP_PORT = 18080
LOCAL_HTTPS_PORT = 443

SPOOF_DOMAINS = {
    b"quasar.yandex.net",
    b"quasar.yandex.ru",
    b"scbh.yandex.net",
}

YANDEX_HARDCODED_IPS = {
    "93.158.134.32",
    "213.180.193.230",
    "213.180.193.76",
    "213.180.193.226",
    "213.180.193.45",
    "213.180.204.80",
}

LOG_LOCK = threading.Lock()


def log(msg: str) -> None:
    ts = time.strftime("%H:%M:%S")
    with LOG_LOCK:
        print(f"[{ts}] {msg}", flush=True)


def parse_dns_question(payload: bytes):
    if len(payload) < 12:
        return None, None, None
    i = 12
    labels = []
    while i < len(payload) and payload[i] != 0:
        ln = payload[i]
        if ln & 0xC0:
            return None, None, None
        labels.append(payload[i + 1 : i + 1 + ln])
        i += 1 + ln
    if i + 5 > len(payload):
        return None, None, None
    qtype = struct.unpack("!H", payload[i + 1 : i + 3])[0]
    qend = i + 5
    return b".".join(labels).lower(), qtype, qend


def build_dns_reply(query: bytes, qend: int, answer_ip: str | None) -> bytes:
    txid = query[:2]
    question = query[12:qend]
    flags = b"\x81\x80"  # standard response, recursion available, no error
    if answer_ip:
        header = txid + flags + struct.pack("!HHHH", 1, 1, 0, 0)
        answer = (
            b"\xc0\x0c"
            + struct.pack("!HHIH", 1, 1, 30, 4)
            + socket.inet_aton(answer_ip)
        )
        return header + question + answer
    else:
        header = txid + flags + struct.pack("!HHHH", 1, 0, 0, 0)
        return header + question


def build_ipv4_udp_packet(src_ip: str, dst_ip: str, src_port: int, dst_port: int, payload: bytes) -> bytes:
    udp_len = 8 + len(payload)
    total_len = 20 + udp_len
    ip_hdr = struct.pack(
        "!BBHHHBBH4s4s",
        0x45,
        0,
        total_len,
        0,
        0x4000,
        64,
        17,  # UDP
        0,
        socket.inet_aton(src_ip),
        socket.inet_aton(dst_ip),
    )
    udp_hdr = struct.pack("!HHHH", src_port, dst_port, udp_len, 0)
    return ip_hdr + udp_hdr + payload


def dns_worker(layer, flt: str, label: str, net_injector: pydivert.WinDivert):
    log(f"Starting {label} DNS worker...")
    with pydivert.WinDivert(flt, layer=layer, priority=100) as w:
        for pkt in w:
            try:
                payload = bytes(pkt.payload) if pkt.payload else b""
                qname, qtype, qend = parse_dns_question(payload)
                if qname in SPOOF_DOMAINS:
                    ans_ip = HOTSPOT_GW if qtype == 1 else None
                    reply_dns = build_dns_reply(payload, qend, ans_ip)
                    raw = build_ipv4_udp_packet(
                        pkt.dst_addr, pkt.src_addr, pkt.dst_port, pkt.src_port, reply_dns
                    )
                    reply_pkt = pydivert.Packet(
                        raw,
                        interface=pkt.interface,
                        direction=Direction.OUTBOUND,
                    )
                    # Inject outbound directly to client on NETWORK layer
                    net_injector.send(reply_pkt, recalculate_checksum=True)
                    log(
                        f"[DNS-{label}] {pkt.src_addr} -> {pkt.dst_addr}: "
                        f"{qname.decode('ascii', 'replace')} (type {qtype}) => {ans_ip or 'NODATA'}"
                    )
                    continue
            except Exception as e:
                log(f"[DNS-{label}] error: {e!r}")
            w.send(pkt, recalculate_checksum=False)


def tcp_nat_worker(net_injector: pydivert.WinDivert):
    """
    1. Rewrites hotspot client TCP:80 -> 192.168.137.1:18080 (and reverses on outbound).
    2. Intercepts forwarded TCP:443 to hardcoded Yandex IPs and DNATs to 192.168.137.1:443
       (and reverses SNAT on outbound).
    """
    # Map (client_ip, client_port, local_port) -> (orig_dst_ip, orig_dst_port)
    nat_table = {}
    nat_lock = threading.Lock()

    # Thread A: Forwarded hardcoded Yandex IPs -> inject inbound to 192.168.137.1:443
    ip_clauses = " or ".join(f"ip.DstAddr == {ip}" for ip in sorted(YANDEX_HARDCODED_IPS))
    fwd_flt = (
        f"tcp and (tcp.DstPort == 443 or tcp.DstPort == 80) and "
        f"ip.SrcAddr >= 192.168.137.2 and ip.SrcAddr <= 192.168.137.254 and ({ip_clauses})"
    )

    def fwd_loop():
        log("Starting NETWORK_FORWARD hardcoded-IP DNAT worker...")
        with pydivert.WinDivert(fwd_flt, layer=Layer.NETWORK_FORWARD, priority=90) as wf:
            for pkt in wf:
                try:
                    orig_dst = pkt.dst_addr
                    orig_dport = pkt.dst_port
                    local_port = LOCAL_HTTPS_PORT if orig_dport == 443 else LOCAL_HTTP_PORT
                    key = (pkt.src_addr, pkt.src_port, local_port)
                    with nat_lock:
                        if key not in nat_table:
                            log(
                                f"[DNAT-FWD] {pkt.src_addr}:{pkt.src_port} -> "
                                f"{orig_dst}:{orig_dport} ==> {HOTSPOT_GW}:{local_port}"
                            )
                        nat_table[key] = (orig_dst, orig_dport)
                    pkt.dst_addr = HOTSPOT_GW
                    pkt.dst_port = local_port
                    # Re-inject on NETWORK layer as INBOUND so local Windows socket receives it
                    in_pkt = pydivert.Packet(
                        bytes(pkt.raw),
                        interface=pkt.interface,
                        direction=Direction.INBOUND,
                    )
                    net_injector.send(in_pkt, recalculate_checksum=True)
                except Exception as e:
                    log(f"[DNAT-FWD] error: {e!r}")
                    wf.send(pkt, recalculate_checksum=False)

    # Thread B: Local NETWORK layer for:
    # - Inbound 192.168.137.x -> 192.168.137.1:80 => rewrite to :18080
    # - Outbound 192.168.137.1:18080 or :443 -> 192.168.137.x => reverse NAT if in nat_table
    net_flt = (
        f"(inbound and tcp and ip.DstAddr == {HOTSPOT_GW} and tcp.DstPort == 80 and "
        f"ip.SrcAddr >= 192.168.137.2 and ip.SrcAddr <= 192.168.137.254) or "
        f"(outbound and tcp and ip.SrcAddr == {HOTSPOT_GW} and "
        f"(tcp.SrcPort == {LOCAL_HTTP_PORT} or tcp.SrcPort == {LOCAL_HTTPS_PORT}) and "
        f"ip.DstAddr >= 192.168.137.2 and ip.DstAddr <= 192.168.137.254)"
    )

    t_fwd = threading.Thread(target=fwd_loop, daemon=True)
    t_fwd.start()

    log("Starting NETWORK HTTP/NAT-reverse worker...")
    with pydivert.WinDivert(net_flt, layer=Layer.NETWORK, priority=80) as wn:
        for pkt in wn:
            try:
                if pkt.is_inbound and pkt.dst_port == 80:
                    key = (pkt.src_addr, pkt.src_port, LOCAL_HTTP_PORT)
                    with nat_lock:
                        nat_table[key] = (HOTSPOT_GW, 80)
                    pkt.dst_port = LOCAL_HTTP_PORT
                    wn.send(pkt, recalculate_checksum=True)
                    continue
                if pkt.is_outbound:
                    key = (pkt.dst_addr, pkt.dst_port, pkt.src_port)
                    with nat_lock:
                        mapped = nat_table.get(key)
                    if mapped:
                        orig_ip, orig_port = mapped
                        pkt.src_addr = orig_ip
                        pkt.src_port = orig_port
                        wn.send(pkt, recalculate_checksum=True)
                        continue
            except Exception as e:
                log(f"[NAT-NET] error: {e!r}")
            wn.send(pkt, recalculate_checksum=False)


def main():
    log(f"hotspot_divert starting (gateway={HOTSPOT_GW}, http={LOCAL_HTTP_PORT}, https={LOCAL_HTTPS_PORT})")
    # Send-only handle on NETWORK layer for injecting spoofed DNS replies & DNATed packets
    net_injector = pydivert.WinDivert("false", layer=Layer.NETWORK, priority=0)
    net_injector.open()

    dns_net_flt = (
        f"inbound and udp.DstPort == 53 and ip.DstAddr == {HOTSPOT_GW} and "
        f"ip.SrcAddr >= 192.168.137.2 and ip.SrcAddr <= 192.168.137.254"
    )
    dns_fwd_flt = (
        f"udp.DstPort == 53 and "
        f"ip.SrcAddr >= 192.168.137.2 and ip.SrcAddr <= 192.168.137.254"
    )

    threads = [
        threading.Thread(target=dns_worker, args=(Layer.NETWORK, dns_net_flt, "LOCAL", net_injector), daemon=True),
        threading.Thread(target=dns_worker, args=(Layer.NETWORK_FORWARD, dns_fwd_flt, "FWD", net_injector), daemon=True),
        threading.Thread(target=tcp_nat_worker, args=(net_injector,), daemon=True),
    ]
    for t in threads:
        t.start()

    log("All WinDivert workers active. Only 192.168.137.2-254 is intercepted.")
    try:
        while True:
            time.sleep(1)
    except KeyboardInterrupt:
        log("Stopping hotspot_divert...")
    finally:
        try:
            net_injector.close()
        except Exception:
            pass


if __name__ == "__main__":
    main()
