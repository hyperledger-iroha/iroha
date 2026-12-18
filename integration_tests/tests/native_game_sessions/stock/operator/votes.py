"""Exchange only public vote frames over loopback with one publisher offline."""

import asyncio
from contextlib import AsyncExitStack
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[5] / "scripts"))
import sumeragi_pq_relay as relay


async def replicate(network, first, last, *paths):
    if len(paths) not in (8, 16) or not 2 <= first <= last <= 64:
        raise ValueError("invalid local vote exchange")
    async with AsyncExitStack() as stack:
        local = [stack.enter_context(relay.directory(Path(p))) for p in paths[::2]]
        destinations = list(map(Path, paths[1::2]))
        # The fourth validator still votes locally and verifies its archive,
        # but nobody receives its vote over the network.
        sources = []
        for fd in local[:3]:
            server = await stack.enter_async_context(await relay.listen(fd, network, 0))
            port = server.sockets[0].getsockname()[1]
            sources.append(relay.Origin(f"http://127.0.0.1:{port}", network))
        inputs = [
            [stack.enter_context(relay.directory(dest / str(i), replica=True)) for i in range(3)]
            for dest in destinations
        ]
        async with asyncio.timeout(180), asyncio.TaskGroup() as tasks:
            for slot, archive in enumerate(local):
                for index, origin in enumerate(sources):
                    if index == slot:
                        continue
                    replica = inputs[slot][index if index < slot else index - 1]
                    tasks.create_task(relay.follow(archive, replica, origin, first, last))
        for height in range(first, last + 1):
            for slot, archive in enumerate(local):
                # The first four local archives belong to this height's voters.
                # During turnover all other processes must replay as observers.
                if bool(relay.read_vote(archive, height)) != (slot < 4):
                    raise ValueError("wrong execution signer for this generation")
                if slot < 3:
                    for source in range(3):
                        actual = relay.read_vote(inputs[slot][source], height)
                        peer = source if source < slot else source + 1
                        if actual != (relay.read_vote(local[peer], height) if peer < 3 else None):
                            raise ValueError("vote was not exchanged exactly as published")
    print(f"replicated {first} {last} 3/4")


if __name__ == "__main__":
    asyncio.run(replicate(sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), *sys.argv[4:]))
