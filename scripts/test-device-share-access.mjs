// 设备页「共享权限」前端纯函数回归：设备视角生效状态、差异提交、None 材料化判定。
// 跑法：node scripts/test-device-share-access.mjs（npm test 自动发现）。
import { createServer } from 'vite';

const server = await createServer({
  configFile: 'vite.config.js',
  server: { middlewareMode: true },
  appType: 'custom',
  logLevel: 'error',
});

let failures = 0;
const check = (name, ok, detail = '') => {
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${ok || !detail ? '' : ` —— ${detail}`}`);
  if (!ok) failures += 1;
};

let seq = 0;
const makeShare = (overrides = {}) => ({
  id: `share-${++seq}`,
  name: `share-${seq}`,
  path: `C:/share-${seq}`,
  createdAt: '2026-01-01T00:00:00Z',
  broadcastEnabled: true,
  includeHidden: false,
  allowWriteBack: true,
  peerAccess: null,
  isDir: true,
  available: true,
  size: null,
  itemCount: 1,
  ...overrides,
});

try {
  const {
    deviceShareAccessFor,
    deviceShareChangeFor,
    deviceShareWillConvertAll,
    planDeviceShareChanges,
  } = await server.ssrLoadModule('/src/lib/shareAccess.ts');

  // 1. 所有设备（None）与仅指定设备（Some）的生效状态。
  const allShare = makeShare({ allowWriteBack: true, includeHidden: false });
  check(
    'None：目标设备可见，权限取共享项级默认',
    JSON.stringify(deviceShareAccessFor(allShare, 'peer-a')) ===
      JSON.stringify({ visible: true, allowWriteBack: true, includeHidden: false }),
  );

  const allHidden = makeShare({ allowWriteBack: false, includeHidden: true });
  check(
    'None：共享项级只读/含隐藏原样作为该设备基准',
    JSON.stringify(deviceShareAccessFor(allHidden, 'peer-a')) ===
      JSON.stringify({ visible: true, allowWriteBack: false, includeHidden: true }),
  );

  const scoped = makeShare({
    peerAccess: [{ peerId: 'peer-b', allowWriteBack: false, includeHidden: true }],
  });
  check(
    'Some：列表内设备用自身授权',
    JSON.stringify(deviceShareAccessFor(scoped, 'peer-b')) ===
      JSON.stringify({ visible: true, allowWriteBack: false, includeHidden: true }),
  );
  check(
    'Some：列表外设备不可见且给新勾选默认权限',
    JSON.stringify(deviceShareAccessFor(scoped, 'peer-a')) ===
      JSON.stringify({ visible: false, allowWriteBack: true, includeHidden: false }),
  );
  check(
    'Some([])：没有任何设备可见',
    deviceShareAccessFor(makeShare({ peerAccess: [] }), 'peer-a').visible === false,
  );

  // 2. 差异提交：无变化/改回原样返回 null，保持 None 不被悄悄缩范围。
  check('None + 默认权限一致：不产生变更', deviceShareChangeFor(allShare, 'peer-a', deviceShareAccessFor(allShare, 'peer-a')) === null);
  check(
    'None + 取消后再恢复一致：仍不产生变更（不材料化）',
    deviceShareChangeFor(allShare, 'peer-a', { visible: true, allowWriteBack: true, includeHidden: false }) === null,
  );
  check(
    'None + 改写回：产生变更且会材料化为仅指定设备',
    JSON.stringify(deviceShareChangeFor(allShare, 'peer-a', { visible: true, allowWriteBack: false, includeHidden: false })) ===
      JSON.stringify({ shareId: allShare.id, visible: true, allowWriteBack: false, includeHidden: false }) &&
      deviceShareWillConvertAll(allShare, 'peer-a', { visible: true, allowWriteBack: false, includeHidden: false }) === true,
  );
  check(
    'None + 取消可见：产生变更且会材料化',
    deviceShareChangeFor(allShare, 'peer-a', { visible: false, allowWriteBack: true, includeHidden: false })?.visible === false &&
      deviceShareWillConvertAll(allShare, 'peer-a', { visible: false, allowWriteBack: true, includeHidden: false }) === true,
  );
  check('Some + 无变化：不产生变更', deviceShareChangeFor(scoped, 'peer-b', deviceShareAccessFor(scoped, 'peer-b')) === null);
  check(
    'Some + 新增可见：带默认权限，不改整体模式',
    JSON.stringify(deviceShareChangeFor(scoped, 'peer-a', { visible: true, allowWriteBack: true, includeHidden: false })) ===
      JSON.stringify({ shareId: scoped.id, visible: true, allowWriteBack: true, includeHidden: false }) &&
      deviceShareWillConvertAll(scoped, 'peer-a', { visible: true, allowWriteBack: true, includeHidden: false }) === false,
  );
  check(
    'Some + 已是不可见：权限字段不同也不算变更',
    deviceShareChangeFor(scoped, 'peer-a', { visible: false, allowWriteBack: false, includeHidden: true }) === null,
  );
  check(
    'Some + 取消可见：产生 visible=false 变更',
    JSON.stringify(deviceShareChangeFor(scoped, 'peer-b', { visible: false, allowWriteBack: false, includeHidden: true })) ===
      JSON.stringify({ shareId: scoped.id, visible: false, allowWriteBack: false, includeHidden: false }),
  );

  // 3. 多共享项汇总只包含真正变化的项。
  const shares = [
    makeShare({ id: 's1', allowWriteBack: true, includeHidden: false }),
    makeShare({ id: 's2', peerAccess: [{ peerId: 'peer-q', allowWriteBack: true, includeHidden: false }] }),
    makeShare({ id: 's3', allowWriteBack: false, includeHidden: false }),
  ];
  const draft = {
    s1: { visible: true, allowWriteBack: true, includeHidden: false }, // 不变
    s2: { visible: true, allowWriteBack: false, includeHidden: true }, // 新增且定制
    s3: { visible: true, allowWriteBack: false, includeHidden: true }, // 改隐藏
  };
  const plan = planDeviceShareChanges(shares, draft, 'peer-a');
  check('汇总只提交变化项（s2、s3）', plan.map((c) => c.shareId).join(',') === 's2,s3', JSON.stringify(plan));
  check(
    '汇总项保留各自权限',
    plan[0].visible === true && plan[0].allowWriteBack === false && plan[0].includeHidden === true &&
      plan[1].visible === true && plan[1].allowWriteBack === false && plan[1].includeHidden === true,
  );
  check('空草稿项被忽略', planDeviceShareChanges(shares, { s1: draft.s1 }, 'peer-a').length === 0);
} finally {
  await server.close();
}

if (failures > 0) {
  console.error(`\n设备共享权限测试 ${failures} 项失败`);
  process.exit(1);
}
console.log('\n设备共享权限测试全部通过');
