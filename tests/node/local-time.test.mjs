import assert from "node:assert/strict";
import test from "node:test";
import createDirector64 from "../../platforms/web/director64.mjs";

test("the Wasm calendar reads local time on each call, including after midnight", async t => {
  const memory = new WebAssembly.Memory({initial: 1});
  let read;
  t.mock.method(WebAssembly, "instantiate", async (_, {env}) => {
    read = env.d64_host_local_time;
    return {instance: {exports: {memory}}};
  });
  const start = new Date(2028, 1, 29, 23, 59, 59);
  t.mock.timers.enable({apis: ["Date"], now: start.getTime()});
  const mod = await createDirector64({locateFile: () => import.meta.url});
  read(8);
  assert.deepEqual([...mod.HEAP32.slice(2, 9)], [2028, 2, 29, 2, 23, 59, 59]);
  t.mock.timers.tick(1000);
  memory.grow(1);
  read(65536);
  assert.deepEqual([...mod.HEAP32.slice(16384, 16391)], [2028, 3, 1, 3, 0, 0, 0]);
});
