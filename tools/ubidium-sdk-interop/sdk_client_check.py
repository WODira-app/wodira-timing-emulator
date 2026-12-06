"""RACE RESULT's own SDK classes against the Wodira emulator's Ubidium.

Uses the SDK's generated `TimingSystemStub` (plaintext: the emulator serves
h2c) to read passings and status, and its `Shout` class to decode the UDP
availability broadcast. Fails loudly on any mismatch.

    python sdk_client_check.py --sdk <ubidium-sdk-dir> --target 127.0.0.1:50051 --shout-port 3603
"""

import argparse
import asyncio
import os
import socket
import sys


async def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--sdk", required=True)
    ap.add_argument("--target", required=True)
    ap.add_argument("--shout-port", type=int, required=True)
    ap.add_argument("--min-passings", type=int, default=5)
    args = ap.parse_args()
    sys.path.insert(0, os.path.join(args.sdk, "python", "ubidium"))

    import grpc
    from google.protobuf import duration_pb2
    import service_passing_pb2 as sp
    import service_pb2_grpc
    import service_status_pb2 as ss
    import status_pb2

    # 1. Shout: UDP broadcast decoded with the SDK's status_pb2.Shout.
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("127.0.0.1", args.shout_port))
    sock.settimeout(10)
    data, addr = sock.recvfrom(4096)
    shout = status_pb2.Shout()
    shout.ParseFromString(data)
    assert shout.status.id == "u-40153", shout
    assert shout.address.startswith("h2c://"), shout.address
    print(f"shout from {addr[0]}: id={shout.status.id} address={shout.address} "
          f"battery={shout.status.battery_slot1.battery.level}%")

    async with grpc.aio.insecure_channel(args.target) as channel:
        await asyncio.wait_for(channel.channel_ready(), 10)
        stub = service_pb2_grpc.TimingSystemStub(channel)

        # 2. Passings from the first file, until stopped; then acknowledge.
        call = stub.OpenPassingStream()
        await call.write(sp.PassingRequest(get=sp.CmdGetPassings(
            start_ref=sp.CmdGetPassings.START_REFERENCE_BEGINNING_OF_FIRST_FILE,
            end_ref=sp.CmdGetPassings.END_REFERENCE_UNTIL_STOPPED)))
        passings, welcome = [], None
        while len(passings) < args.min_passings:
            r = await asyncio.wait_for(call.read(), 30)
            kind = r.WhichOneof("response")
            if kind == "welcome":
                welcome = r.welcome
            elif kind == "passing":
                passings.append(r.passing)
            else:
                raise AssertionError(f"unexpected {r}")
        ids = [p.id for p in passings]
        assert ids == list(range(1, len(ids) + 1)), ids
        for p in passings:
            assert p.transponder.id, p
            assert p.time.utc.seconds > 1_700_000_000, p
            assert p.src.device_id == "u-40153", p
            assert p.WhichOneof("data") == "passive", p
            assert p.transponder.WhichOneof("data") == "passive", p
            assert p.no.no == p.id, p
        await call.write(sp.PassingRequest(ack=sp.CmdAckPassing(id=ids[-1])))
        await call.write(sp.PassingRequest(stop=sp.CmdStopPassings()))
        await call.done_writing()
        print(f"passings 1..{ids[-1]} read with the SDK classes (welcome {welcome is not None}), "
              f"first: {passings[0].transponder.id} at {passings[0].time.utc.ToJsonString()}")

        # 3. Resume by id with a count: exactly that many, from that id.
        call = stub.OpenPassingStream()
        await call.write(sp.PassingRequest(get=sp.CmdGetPassings(id=2, count=3)))
        got = []
        while len(got) < 3:
            r = await asyncio.wait_for(call.read(), 10)
            if r.WhichOneof("response") == "passing":
                got.append(r.passing.id)
        assert got == [2, 3, 4], got
        try:
            extra = await asyncio.wait_for(call.read(), 1.5)
            assert extra.WhichOneof("response") != "passing", f"count ignored: {extra}"
        except asyncio.TimeoutError:
            pass
        call.cancel()
        print("resume by id with count=3: 2, 3, 4 and nothing more")

        # 4. Status stream: full status, then partial updates.
        call = stub.OpenStatusStream()
        await call.write(ss.StatusRequest(get=ss.CmdGetStatus(continues=True, push_time=duration_pb2.Duration(seconds=1))))
        first = await asyncio.wait_for(call.read(), 10)
        st = first.status
        assert st.id == "u-40153" and st.version and st.HasField("battery_slot1"), st
        assert st.battery_slot1.battery.level > 0 and st.gps.WhichOneof("data") in ("location", "no_fix"), st
        update = await asyncio.wait_for(call.read(), 5)
        assert update.WhichOneof("response") == "status", update
        assert not update.status.HasField("id"), "updates carry only changed fields"
        call.cancel()
        print(f"status: {st.id} v{st.version} battery {st.battery_slot1.battery.level}% "
              f"gps {st.gps.WhichOneof('data')} {st.temperature} °C; partial update received")


if __name__ == "__main__":
    asyncio.run(main())
