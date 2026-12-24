// 搜索纯函数的回归测试：原文/拼音匹配、预建索引、文件筛选、排序与分批。
// 跑法：node scripts/test-search.mjs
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

try {
  const {
    buildLazySearchIndex,
    buildSearchIndex,
    filterConvoSearchIndex,
    filterSearchIndex,
    joinSearchText,
    matchedSearchFields,
    matchesSearch,
    paginateSearchResults,
    prepareSearchPinyinChunk,
    prepareSearchText,
    queryNeedsPinyin,
    SEARCH_PAGE_SIZE,
  } = await server.ssrLoadModule('/src/lib/search.ts');
  const { resolveJumpPin } = await server.ssrLoadModule('/src/lib/scroll.ts');
  const { CHAT_FILE_KEEP, isActiveChatFile, trimChatFiles } = await server.ssrLoadModule('/src/lib/chatFiles.ts');
  const {
    SEARCH_DEBOUNCE_MS,
    inboxRelativePath,
    joinRelativePath,
    mergeSearchResults,
    relativeUnderRoot,
    runRecursiveSearch,
    shareAbsolutePath,
  } = await server.ssrLoadModule('/src/lib/fileSearch.ts');

  // ── 原文 / 拼音匹配 ──────────────────────────────────────────────
  check('中文原文命中', matchesSearch('布局效果测试', '布局'));
  check('英文大小写不敏感', matchesSearch('Hello OrbDrop', 'orbdrop'));
  check('空查询恒命中', matchesSearch('任意内容', '   '));
  check('全拼命中中文', matchesSearch('布局效果', 'buju'));
  check('全拼跨空格命中', matchesSearch('布局效果', 'bu ju'));
  check('拼音首字母命中', matchesSearch('布局效果', 'bj'));
  check('不匹配返回 false', !matchesSearch('布局效果', 'zzzz'));
  check('中文不匹配不误走拼音', !matchesSearch('布局效果', '设计'));

  const prepared = prepareSearchText('布局效果 hello');
  check('预计算保留原文小写', prepared.lower.includes('hello') && prepared.lower.includes('布局'));
  check('预计算包含全拼', prepared.pinyinFull.includes('buju'));
  check('预计算包含首字母', prepared.pinyinInitials.includes('bj'));
  check('纯英文预计算不跑首字母', prepareSearchText('hello').pinyinInitials === '');

  // ── 建索引 / 过滤 / 排序 ────────────────────────────────────────
  const records = [
    { id: 'a', text: '布局效果 旧消息', at: 100, isFile: false, payload: { name: 'a' } },
    { id: 'b', text: '设计稿-最终版.zip', at: 300, isFile: true, payload: { name: 'b' } },
    { id: 'c', text: '季度报告.pdf', at: 200, isFile: true, payload: { name: 'c' } },
    { id: 'd', text: '布局效果 新消息', at: 200, isFile: false, payload: { name: 'd' } },
  ];
  const index = buildSearchIndex(records);
  check('建索引保留顺序与载荷', index.length === 4 && index[2].payload.name === 'c' && index[2].order === 2);
  check('建索引预计算全拼', index[0].pinyinFull.includes('buju') && index[0].lower.includes('布局效果'));

  const ids = (list) => list.map((entry) => entry.payload.name).join(',');

  check('空查询且未开只看文件返回空', filterSearchIndex(index, '').length === 0);
  check(
    '空查询只看文件：只含文件且最新在前',
    ids(filterSearchIndex(index, '', { filesOnly: true })) === 'b,c',
    ids(filterSearchIndex(index, '', { filesOnly: true })),
  );
  check(
    '中文查询按时间倒序',
    ids(filterSearchIndex(index, '布局')) === 'd,a',
    ids(filterSearchIndex(index, '布局')),
  );
  check(
    '拼音全拼查询命中',
    ids(filterSearchIndex(index, 'buju')) === 'd,a',
    ids(filterSearchIndex(index, 'buju')),
  );
  check(
    '拼音首字母查询命中',
    ids(filterSearchIndex(index, 'bj')) === 'd,a',
    ids(filterSearchIndex(index, 'bj')),
  );
  check(
    '查询 + 只看文件：中文只命中文件',
    ids(filterSearchIndex(index, '报告', { filesOnly: true })) === 'c',
    ids(filterSearchIndex(index, '报告', { filesOnly: true })),
  );
  check(
    '查询 + 只看文件：文字消息被过滤',
    filterSearchIndex(index, '布局', { filesOnly: true }).length === 0,
  );
  check(
    '查询按时间倒序排列',
    ids(filterSearchIndex(index, '消息')) === 'd,a',
    ids(filterSearchIndex(index, '消息')),
  );
  const sameMs = buildSearchIndex([
    { id: 'm1', text: '同毫秒 第一条', at: 500, isFile: false, payload: { name: 'm1' } },
    { id: 'm2', text: '同毫秒 第二条', at: 500, isFile: false, payload: { name: 'm2' } },
    { id: 'm3', text: '同毫秒 第三条', at: 500, isFile: false, payload: { name: 'm3' } },
  ]);
  check(
    '同一毫秒按索引倒序稳定排列',
    ids(filterSearchIndex(sameMs, '同毫秒')) === 'm3,m2,m1',
    ids(filterSearchIndex(sameMs, '同毫秒')),
  );
  check(
    '过滤不修改原索引顺序',
    ids(index) === 'a,b,c,d',
    ids(index),
  );

  // ── 检索文本去重 / 预处理缓存 / 懒索引分批补算 ────────────────────
  check(
    '拼接检索文本去重且保留顺序',
    joinSearchText(['布局效果', '布局效果', '我', '', '我', '文件.zip']) === '布局效果\n我\n文件.zip',
    JSON.stringify(joinSearchText(['布局效果', '布局效果', '我', '', '我', '文件.zip'])),
  );

  const textCache = new Map();
  const firstPrepared = prepareSearchText('布局效果', textCache);
  const reusedPrepared = prepareSearchText('布局效果', textCache);
  check('预处理结果按原文缓存复用', textCache.size === 1 && firstPrepared === reusedPrepared);
  check(
    '中文拼音全拼与首字母都算对',
    firstPrepared.pinyinFull.includes('buju') && firstPrepared.pinyinInitials.includes('bj'),
    `${firstPrepared.pinyinFull} / ${firstPrepared.pinyinInitials}`,
  );
  check('拉丁查询判定', queryNeedsPinyin('buju') && queryNeedsPinyin('bj') && !queryNeedsPinyin('布局'));

  const lazyCache = new Map();
  const lazyRecords = [
    { id: 'l1', text: '布局效果 旧消息', at: 100, isFile: false, payload: { name: 'l1' } },
    { id: 'l2', text: 'hello world', at: 200, isFile: false, payload: { name: 'l2' } },
    { id: 'l3', text: '布局效果 新消息', at: 300, isFile: false, payload: { name: 'l3' } },
  ];
  const lazy = buildLazySearchIndex(lazyRecords, lazyCache);
  check(
    '懒索引初建不跑拼音',
    lazy.length === 3 && lazy[0].pinyinReady === false && lazy[1].pinyinReady === true && lazyCache.size === 0,
    `ready=${lazy.map((e) => e.pinyinReady).join(',')} cache=${lazyCache.size}`,
  );
  check(
    '懒索引中文查询无需拼音即可命中',
    ids(filterSearchIndex(lazy, '布局')) === 'l3,l1',
    ids(filterSearchIndex(lazy, '布局')),
  );
  check(
    '懒索引拉丁查询在补算前不误判拼音',
    filterSearchIndex(lazy, 'buju').length === 0,
    ids(filterSearchIndex(lazy, 'buju')),
  );
  const firstChunk = prepareSearchPinyinChunk(lazy, 0, lazyCache, 1);
  check(
    '拼音分批补算每次最多一条',
    firstChunk.processed === 1 && firstChunk.next === 1 && lazy[0].pinyinReady === true && lazy[2].pinyinReady === false,
    JSON.stringify(firstChunk),
  );
  const restChunk = prepareSearchPinyinChunk(lazy, firstChunk.next, lazyCache, 10);
  check(
    '拼音补算完成并写入缓存',
    restChunk.processed === 1 && restChunk.next === 3 && lazy[2].pinyinReady === true && lazyCache.has('布局效果 旧消息'),
    JSON.stringify(restChunk),
  );
  check(
    '补算后全拼与首字母按原语义命中',
    ids(filterSearchIndex(lazy, 'buju')) === 'l3,l1' && ids(filterSearchIndex(lazy, 'bj')) === 'l3,l1',
    `${ids(filterSearchIndex(lazy, 'buju'))} / ${ids(filterSearchIndex(lazy, 'bj'))}`,
  );
  const rebuiltLazy = buildLazySearchIndex(lazyRecords, lazyCache);
  check(
    '重建懒索引复用已缓存拼音',
    rebuiltLazy.every((entry) => entry.pinyinReady === true) &&
      ids(filterSearchIndex(rebuiltLazy, 'buju')) === 'l3,l1',
    ids(filterSearchIndex(rebuiltLazy, 'buju')),
  );

  // ── 会话匹配（全局搜索的「会话」分组）────────────────────────────
  const convoRecords = [
    { id: 'c-recent', text: '设计群', at: 100, isFile: false, payload: { key: 'grp:1' } },
    { id: 'c-alice', text: 'Alice-PC', at: 200, isFile: false, payload: { key: 'dev:a' } },
    { id: 'c-bob', text: 'Bob-Phone', at: 300, isFile: false, payload: { key: 'dev:b' } },
    { id: 'c-review', text: '设计评审群', at: 400, isFile: false, payload: { key: 'grp:2' } },
  ];
  const convoIndex = buildSearchIndex(convoRecords);
  const convoKeys = (list) => list.map((entry) => entry.payload.key).join(',');
  check(
    '会话中文名命中',
    convoKeys(filterConvoSearchIndex(convoIndex, '设计')) === 'grp:1,grp:2',
    convoKeys(filterConvoSearchIndex(convoIndex, '设计')),
  );
  check(
    '会话英文大小写不敏感',
    convoKeys(filterConvoSearchIndex(convoIndex, 'alice')) === 'dev:a' &&
      convoKeys(filterConvoSearchIndex(convoIndex, 'BOB')) === 'dev:b',
    `${convoKeys(filterConvoSearchIndex(convoIndex, 'alice'))} / ${convoKeys(filterConvoSearchIndex(convoIndex, 'BOB'))}`,
  );
  check(
    '会话全拼命中',
    convoKeys(filterConvoSearchIndex(convoIndex, 'sheji')) === 'grp:1,grp:2' &&
      convoKeys(filterConvoSearchIndex(convoIndex, 'shenji')) === '',
    convoKeys(filterConvoSearchIndex(convoIndex, 'sheji')),
  );
  check(
    '会话拼音首字母命中',
    convoKeys(filterConvoSearchIndex(convoIndex, 'sj')) === 'grp:1,grp:2',
    convoKeys(filterConvoSearchIndex(convoIndex, 'sj')),
  );
  check(
    '会话多结果保持列表原顺序且稳定',
    convoKeys(filterConvoSearchIndex(convoIndex, '设计')) === convoKeys(filterConvoSearchIndex(convoIndex, '设计')) &&
      convoKeys(filterConvoSearchIndex(convoIndex, '设计')) === 'grp:1,grp:2',
    convoKeys(filterConvoSearchIndex(convoIndex, '设计')),
  );
  check(
    '会话空查询不列出全部会话',
    filterConvoSearchIndex(convoIndex, '').length === 0 && filterConvoSearchIndex(convoIndex, '   ').length === 0,
  );
  check(
    '会话不匹配返回空',
    filterConvoSearchIndex(convoIndex, 'zzzz').length === 0,
  );
  check(
    '只显示文件传输记录时隐藏会话分组',
    filterConvoSearchIndex(convoIndex, '设计', { filesOnly: true }).length === 0 &&
      filterConvoSearchIndex(convoIndex, '设计', { filesOnly: false }).length === 2,
  );

  const lazyConvoCache = new Map();
  const lazyConvos = buildLazySearchIndex(convoRecords, lazyConvoCache);
  check(
    '会话懒索引初建不跑拼音',
    lazyConvos[0].pinyinReady === false && lazyConvos[1].pinyinReady === true && lazyConvoCache.size === 0,
  );
  check(
    '会话懒索引拼音补算前不误判',
    filterConvoSearchIndex(lazyConvos, 'sheji').length === 0,
  );
  prepareSearchPinyinChunk(lazyConvos, 0, lazyConvoCache, Infinity);
  check(
    '会话懒索引补算后全拼与首字母命中',
    convoKeys(filterConvoSearchIndex(lazyConvos, 'sheji')) === 'grp:1,grp:2' &&
      convoKeys(filterConvoSearchIndex(lazyConvos, 'sj')) === 'grp:1,grp:2' &&
      lazyConvoCache.has('设计群'),
    `${convoKeys(filterConvoSearchIndex(lazyConvos, 'sheji'))} / ${convoKeys(filterConvoSearchIndex(lazyConvos, 'sj'))}`,
  );

  // ── 分批 ───────────────────────────────────────────────────────
  const all = ['1', '2', '3', '4', '5'];
  const first = paginateSearchResults(all, 2);
  check('第一批数量', first.shown.length === 2 && first.total === 5 && first.remaining === 3);
  check('第一批内容', first.shown.join(',') === '1,2');
  const last = paginateSearchResults(all, 10);
  check('超过总数时剩余为 0', last.shown.length === 5 && last.remaining === 0);
  const none = paginateSearchResults(all, 0);
  check('limit 为 0 时不展示', none.shown.length === 0 && none.remaining === 5);
  check('默认批大小为正数', Number.isInteger(SEARCH_PAGE_SIZE) && SEARCH_PAGE_SIZE > 0);

  // ── 跳转定位的吸底判定（未读恰在渲染窗口末端）────────────────────
  const windowEndJump = resolveJumpPin(true, true);
  check(
    '跳转未读落在渲染窗口底但后面还有消息：不吸底并加载后续',
    windowEndJump.pinned === false && windowEndJump.loadLater === true && windowEndJump.clearUnseen === false,
    JSON.stringify(windowEndJump),
  );
  const timelineEndJump = resolveJumpPin(true, false);
  check(
    '跳转落在完整时间线底部：吸底并清零未读',
    timelineEndJump.pinned === true && timelineEndJump.loadLater === false && timelineEndJump.clearUnseen === true,
    JSON.stringify(timelineEndJump),
  );
  const middleJump = resolveJumpPin(false, true);
  check(
    '跳转未到窗口底部：保持不吸底',
    middleJump.pinned === false && middleJump.loadLater === false && middleJump.clearUnseen === false,
    JSON.stringify(middleJump),
  );

  // ── 懒索引先展示原文命中，拼音补算后再合并 ───────────────────────
  const mixRecords = [
    { id: 'mix-zh', text: '布局效果', at: 300, isFile: false, payload: { name: 'mix-zh' } },
    { id: 'mix-en', text: 'bj-report.pdf', at: 400, isFile: false, payload: { name: 'mix-en' } },
  ];
  const mixLazy = buildLazySearchIndex(mixRecords, new Map());
  const rawHits = filterSearchIndex(mixLazy, 'bj');
  check(
    '拼音补算前原文命中立即可见',
    ids(rawHits) === 'mix-en' && mixLazy[0].pinyinReady === false,
    ids(rawHits),
  );
  prepareSearchPinyinChunk(mixLazy, 0, undefined, Infinity);
  const mergedHits = filterSearchIndex(mixLazy, 'bj');
  const fullHits = filterSearchIndex(buildSearchIndex(mixRecords), 'bj');
  check(
    '拼音补算合并后与完整索引的筛选排序一致',
    ids(mergedHits) === ids(fullHits) && ids(mergedHits) === 'mix-en,mix-zh',
    `${ids(mergedHits)} / ${ids(fullHits)}`,
  );
  check(
    '合并前后原文命中的结果键保持稳定',
    rawHits[0].id === mergedHits.find((entry) => entry.id === rawHits[0].id)?.id,
  );

  // ── 搜索结果解释命中字段（引用内容 / 原设备名）───────────────────
  const fieldRecord = {
    id: 'field-1',
    text: joinSearchText(['普通正文', '当前备注', '旧设备名', '引用里的关键字']),
    at: 100,
    isFile: false,
    payload: { name: 'field-1' },
    fields: [
      { kind: 'body', text: '普通正文' },
      { kind: 'who', text: '当前备注' },
      { kind: 'fromName', text: '旧设备名' },
      { kind: 'quote', text: '引用里的关键字' },
    ],
  };
  const fieldIndex = buildSearchIndex([fieldRecord]);
  check('搜索索引保留拆分字段元数据', fieldIndex[0].fields?.length === 4);
  check(
    '正文未命中时解释命中引用内容',
    JSON.stringify(matchedSearchFields(fieldIndex[0], '关键字')) === JSON.stringify(['quote']),
    JSON.stringify(matchedSearchFields(fieldIndex[0], '关键字')),
  );
  check(
    '正文未命中时解释命中历史设备名',
    JSON.stringify(matchedSearchFields(fieldIndex[0], '旧设备')) === JSON.stringify(['fromName']),
    JSON.stringify(matchedSearchFields(fieldIndex[0], '旧设备')),
  );
  check(
    '拼音查询也能解释命中字段',
    JSON.stringify(matchedSearchFields(fieldIndex[0], 'yinyong')) === JSON.stringify(['quote']),
    JSON.stringify(matchedSearchFields(fieldIndex[0], 'yinyong')),
  );
  check(
    '命中字段解释不改变原匹配规则',
    ids(filterSearchIndex(fieldIndex, '关键字')) === 'field-1' &&
      matchedSearchFields(fieldIndex[0], '不存在').length === 0,
  );

  // ── 文件消息保留上限与后端一致 ───────────────────────────────────
  const mkFile = (id, at, extra = {}) => ({
    id,
    at,
    fromMe: true,
    name: `${id}.bin`,
    isDir: false,
    peerId: '',
    size: '1 KB',
    targets: 1,
    failed: 0,
    pct: 100,
    sending: false,
    batchId: '',
    chatBatchId: '',
    groupId: '',
    perTargets: [],
    inviteId: '',
    upload: false,
    inviteState: 'received',
    received: 0,
    bytes: 0,
    path: '',
    count: 0,
    ...extra,
  });
  check('前端文件消息上限与后端一致为 500', CHAT_FILE_KEEP === 500);
  const smallFiles = [mkFile('f1', 1), mkFile('f2', 2)];
  check('未超限时原样保留列表', trimChatFiles(smallFiles) === smallFiles);
  const manyEnded = Array.from({ length: 505 }, (_, i) => mkFile(`e${i}`, i));
  const trimmedEnded = trimChatFiles(manyEnded);
  check(
    '超过 500 条时裁掉最旧的已结束记录',
    trimmedEnded.length === 500 && trimmedEnded[0].id === 'e5' && trimmedEnded.at(-1).id === 'e504',
    `${trimmedEnded.length}/${trimmedEnded[0]?.id}/${trimmedEnded.at(-1)?.id}`,
  );
  const withActive = [
    mkFile('old-active', 0, { sending: true }),
    ...Array.from({ length: 502 }, (_, i) => mkFile(`ended-${i}`, i + 1)),
  ];
  const trimmedActive = trimChatFiles(withActive);
  check(
    '裁剪时优先保留进行中的传输并保持原顺序',
    trimmedActive.length === 500 &&
      trimmedActive[0].id === 'old-active' &&
      trimmedActive[1].id === 'ended-3' &&
      trimmedActive.at(-1).id === 'ended-501',
    `${trimmedActive.length}/${trimmedActive[0]?.id}/${trimmedActive[1]?.id}/${trimmedActive.at(-1)?.id}`,
  );
  check(
    '等待同意与接收中的邀请也算进行中',
    isActiveChatFile(mkFile('p', 1, { inviteState: 'pending' })) &&
      isActiveChatFile(mkFile('a', 1, { inviteState: 'accepted' })) &&
      !isActiveChatFile(mkFile('r', 1, { inviteState: 'received' })),
  );
  const allActive = Array.from({ length: 501 }, (_, i) => mkFile(`a${i}`, i, { inviteState: 'accepted' }));
  const trimmedAllActive = trimChatFiles(allActive);
  check(
    '全部都是进行中传输时也只保留最新 500 条',
    trimmedAllActive.length === 500 && trimmedAllActive[0].id === 'a1' && trimmedAllActive.at(-1).id === 'a500',
    `${trimmedAllActive.length}/${trimmedAllActive[0]?.id}/${trimmedAllActive.at(-1)?.id}`,
  );

  // ── 文件页递归搜索（纯遍历 / 合并 / 上限 / 取消）──────────────────────
  const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const makeTreeLoader = (tree, opts = {}) => {
    let active = 0;
    let maxActive = 0;
    const calls = [];
    const load = async (path) => {
      calls.push(path);
      active += 1;
      maxActive = Math.max(maxActive, active);
      try {
        if (opts.delay) await wait(opts.delay);
        const node = tree[path];
        if (node instanceof Error) throw node;
        if (node === 'hang') return new Promise(() => {});
        return node ?? [];
      } finally {
        active -= 1;
      }
    };
    return { load, calls, stats: () => ({ active, maxActive }) };
  };
  const rootOf = (id, label, loader, dirPath = '') => ({
    id,
    label,
    dirPath,
    load: loader,
  });

  check('搜索输入防抖在 180~250ms', SEARCH_DEBOUNCE_MS >= 180 && SEARCH_DEBOUNCE_MS <= 250, String(SEARCH_DEBOUNCE_MS));
  check('相对路径拼接', joinRelativePath('', 'a') === 'a' && joinRelativePath('a', 'b') === 'a/b');
  check(
    '收件相对下载目录路径（含 Windows 大小写不敏感）',
    inboxRelativePath('c:\\Users\\u\\Downloads', {
      name: '报告.pdf',
      path: 'C:\\Users\\u\\Downloads\\Alice-PC\\报告.pdf',
      from: 'Alice-PC',
    }) === 'Alice-PC/报告.pdf' &&
      relativeUnderRoot('C:\\Users\\u\\Downloads', 'D:\\Other\\x.txt') === null,
    inboxRelativePath('C:\\Users\\u\\Downloads', {
      name: '报告.pdf',
      path: 'C:\\Users\\u\\Downloads\\Alice-PC\\报告.pdf',
      from: 'Alice-PC',
    }),
  );
  check(
    '收件不在下载目录下时回退发送方/名称',
    inboxRelativePath('C:\\Users\\u\\Downloads', { name: 'x.txt', path: 'D:\\Other\\x.txt', from: 'Bob' }) === 'Bob/x.txt',
  );
  check(
    '共享项绝对路径拼接',
    shareAbsolutePath('C:\\Work\\项目文档', 'docs/2026/预算.xlsx') === 'C:\\Work\\项目文档/docs/2026/预算.xlsx' &&
      shareAbsolutePath('C:\\Work\\项目文档\\', '') === 'C:\\Work\\项目文档\\',
    shareAbsolutePath('C:\\Work\\项目文档', 'docs/2026/预算.xlsx'),
  );

  const recursiveTree = {
    '': [
      { name: 'a', isDir: true, dirPath: 'a', size: 0 },
      { name: '报告.pdf', isDir: false, size: 10 },
    ],
    a: [
      { name: 'b', isDir: true, dirPath: 'a/b', size: 0 },
      { name: '预算.xlsx', isDir: false, size: 20 },
    ],
    'a/b': [{ name: '深层说明.md', isDir: false, size: 30 }],
  };
  const recursiveLoader = makeTreeLoader(recursiveTree);
  const rTree = await runRecursiveSearch({
    query: '预算',
    roots: [rootOf('share-1', '项目文档', recursiveLoader.load)],
  });
  check(
    '递归命中多级子目录文件（名称 + 相对路径 + 展示路径）',
    rTree.hits.length === 1 &&
      rTree.hits[0].name === '预算.xlsx' &&
      rTree.hits[0].relPath === 'a/预算.xlsx' &&
      rTree.hits[0].displayPath === '项目文档/a/预算.xlsx' &&
      rTree.hits[0].key === 'share-1\u0000a/预算.xlsx',
    JSON.stringify(rTree.hits),
  );
  check(
    '递归访问计数 / 目录数 / 未触限',
    rTree.visited === 5 && rTree.directories === 3 && !rTree.entryLimitReached && !rTree.matchLimitReached &&
      rTree.matchLimit === 500,
    JSON.stringify(rTree),
  );
  const rPinyin = await runRecursiveSearch({
    query: 'yusuan',
    roots: [rootOf('share-1', '项目文档', makeTreeLoader(recursiveTree).load)],
  });
  const rInitials = await runRecursiveSearch({
    query: 'ys',
    roots: [rootOf('share-1', '项目文档', makeTreeLoader(recursiveTree).load)],
  });
  check(
    '递归全拼与首字母匹配',
    rPinyin.hits.length === 1 && rPinyin.hits[0].name === '预算.xlsx' &&
      rInitials.hits.some((h) => h.name === '预算.xlsx'),
    `${JSON.stringify(rPinyin.hits)} / ${JSON.stringify(rInitials.hits)}`,
  );
  const rPath = await runRecursiveSearch({
    query: 'a/b',
    roots: [rootOf('share-1', '项目文档', makeTreeLoader(recursiveTree).load)],
  });
  check(
    '递归按路径片段命中目录与子文件',
    rPath.hits.some((h) => h.isDir && h.name === 'b') && rPath.hits.some((h) => h.name === '深层说明.md'),
    JSON.stringify(rPath.hits.map((h) => `${h.name}:${h.relPath}`)),
  );

  const sameNameTree = {
    '': [
      { name: 'x', isDir: true, dirPath: 'x' },
      { name: 'y', isDir: true, dirPath: 'y' },
    ],
    x: [{ name: '同名.txt', isDir: false, size: 1 }],
    y: [{ name: '同名.txt', isDir: false, size: 2 }],
  };
  const rSame = await runRecursiveSearch({
    query: '同名',
    roots: [rootOf('share-dup', '共享', makeTreeLoader(sameNameTree).load)],
  });
  check(
    '同名不同路径分别命中且 key 不同',
    rSame.hits.length === 2 &&
      rSame.hits[0].key !== rSame.hits[1].key &&
      rSame.hits.map((h) => h.displayPath).join(',') === '共享/x/同名.txt,共享/y/同名.txt',
    JSON.stringify(rSame.hits.map((h) => `${h.key}|${h.displayPath}`)),
  );

  const orderTree = {
    '': [
      { name: '目标目录', isDir: true, dirPath: '目标目录' },
      { name: '目标.txt', isDir: false },
    ],
    '目标目录': [{ name: '目标子文件.txt', isDir: false }],
  };
  const rOrder = await runRecursiveSearch({
    query: '目标',
    roots: [rootOf('share-order', '共享', makeTreeLoader(orderTree).load)],
  });
  check(
    '命中排序稳定：BFS（同层原顺序，父目录先于子项）',
    rOrder.hits.map((h) => h.displayPath).join(',') ===
      '共享/目标目录,共享/目标.txt,共享/目标目录/目标子文件.txt' &&
      rOrder.hits[0].isDir === true,
    JSON.stringify(rOrder.hits.map((h) => h.displayPath)),
  );

  const fiveFilesTree = {
    '': Array.from({ length: 5 }, (_, i) => ({
      name: `样本${i + 1}.txt`,
      isDir: false,
      size: i + 1,
    })),
  };
  const rEntries = await runRecursiveSearch({
    query: '样本',
    maxEntries: 3,
    roots: [rootOf('share-limit', '共享', makeTreeLoader(fiveFilesTree).load)],
  });
  check(
    '访问条目上限：达到上限即停止并标记部分结果',
    rEntries.visited === 3 && rEntries.entryLimitReached === true &&
      rEntries.matchLimitReached === false && rEntries.hits.length === 3,
    JSON.stringify(rEntries),
  );
  const rMatches = await runRecursiveSearch({
    query: '样本',
    maxMatches: 2,
    roots: [rootOf('share-limit', '共享', makeTreeLoader(fiveFilesTree).load)],
  });
  check(
    '匹配上限：达到上限即停止并标记部分结果',
    rMatches.hits.length === 2 && rMatches.matchLimitReached === true &&
      rMatches.matchLimit === 2 && rMatches.entryLimitReached === false,
    JSON.stringify(rMatches),
  );

  const depthTree = {
    '': [{ name: 'level1', isDir: true, dirPath: 'level1' }],
    level1: [
      { name: 'level2', isDir: true, dirPath: 'level1/level2' },
      { name: 'mid.txt', isDir: false },
    ],
    'level1/level2': [{ name: 'level3', isDir: true, dirPath: 'level1/level2/level3' }],
    'level1/level2/level3': [{ name: 'deep.txt', isDir: false }],
  };
  const rDepthMid = await runRecursiveSearch({
    query: 'mid',
    maxDepth: 2,
    roots: [rootOf('share-depth', '共享', makeTreeLoader(depthTree).load)],
  });
  const rDepthDeep = await runRecursiveSearch({
    query: 'deep',
    maxDepth: 2,
    roots: [rootOf('share-depth', '共享', makeTreeLoader(depthTree).load)],
  });
  check(
    '最大深度限制：第 2 层仍命中、第 4 层不再下钻',
    rDepthMid.hits.length === 1 && rDepthMid.hits[0].name === 'mid.txt' &&
      rDepthDeep.hits.length === 0 && rDepthDeep.visited === 3,
    `${JSON.stringify(rDepthMid.hits)} / ${JSON.stringify(rDepthDeep)}`,
  );

  const errorTree = {
    '': [
      { name: 'bad', isDir: true, dirPath: 'bad' },
      { name: 'slow', isDir: true, dirPath: 'slow' },
      { name: 'good', isDir: true, dirPath: 'good' },
    ],
    bad: new Error('denied'),
    slow: 'hang',
    good: [{ name: '找到.txt', isDir: false, size: 7 }],
  };
  const errLoader = makeTreeLoader(errorTree);
  const startedAt = Date.now();
  const rError = await runRecursiveSearch({
    query: '找到',
    timeoutMs: 40,
    roots: [rootOf('share-err', '共享', errLoader.load)],
  });
  const errElapsed = Date.now() - startedAt;
  check(
    '单个目录失败 / 超时静默跳过，不影响其它目录',
    rError.hits.length === 1 && rError.hits[0].name === '找到.txt' &&
      rError.directories === 2 && rError.entryLimitReached === false && errElapsed < 1000,
    JSON.stringify({ rError, errElapsed }),
  );

  const manyDirsTree = {
    '': Array.from({ length: 5 }, (_, i) => ({
      name: `dir${i}`,
      isDir: true,
      dirPath: `dir${i}`,
    })),
  };
  for (let i = 0; i < 5; i += 1) manyDirsTree[`dir${i}`] = [];
  const concLoader = makeTreeLoader(manyDirsTree, { delay: 15 });
  const rConc = await runRecursiveSearch({
    query: '无',
    concurrency: 2,
    roots: [rootOf('share-conc', '共享', concLoader.load)],
  });
  check(
    '并发上限生效（concurrency=2）',
    concLoader.stats().maxActive === 2 && rConc.directories === 6 && rConc.visited === 5,
    JSON.stringify({ stats: concLoader.stats(), rConc }),
  );

  let releaseOld;
  const oldGate = new Promise((resolve) => {
    releaseOld = resolve;
  });
  let oldLoads = 0;
  const acAbort = new AbortController();
  const oldProgress = [];
  const oldRun = runRecursiveSearch({
    query: '迟到',
    roots: [
      rootOf('old', '旧共享', async () => {
        oldLoads += 1;
        await oldGate;
        return [{ name: '迟到.txt', isDir: false }];
      }),
    ],
    signal: acAbort.signal,
    onProgress: (batch) => oldProgress.push(...batch),
  });
  await wait(10);
  acAbort.abort();
  const abortedResult = await oldRun;
  releaseOld();
  await wait(20);
  check(
    '取消后立即返回、迟到结果不触发进度回调',
    abortedResult.cancelled === true && abortedResult.hits.length === 0 &&
      oldProgress.length === 0 && oldLoads === 1,
    JSON.stringify({ abortedResult, oldProgress, oldLoads }),
  );

  let releaseStale;
  const staleGate = new Promise((resolve) => {
    releaseStale = resolve;
  });
  const acStale = new AbortController();
  const staleProgress = [];
  const staleRun = runRecursiveSearch({
    query: '旧词',
    roots: [
      rootOf('old', '旧共享', async () => {
        await staleGate;
        return [{ name: '旧命中.txt', isDir: false }];
      }),
    ],
    signal: acStale.signal,
    onProgress: (batch) => staleProgress.push(...batch),
  });
  await wait(10);
  acStale.abort();
  const freshResult = await runRecursiveSearch({
    query: '新词',
    roots: [rootOf('new', '新共享', async () => [{ name: '新词.txt', isDir: false }])],
  });
  releaseStale();
  const staleResult = await staleRun;
  await wait(10);
  check(
    '换代后旧遍历的迟到结果不污染新状态',
    staleResult.cancelled === true && staleResult.hits.length === 0 &&
      staleProgress.length === 0 && freshResult.hits.length === 1 &&
      freshResult.hits[0].name === '新词.txt',
    JSON.stringify({ staleResult, freshResult }),
  );

  const topMerged = [{ key: 'a' }, { key: 'b' }];
  const mergedSearch = mergeSearchResults(topMerged, [{ key: 'b' }, { key: 'c' }, { key: 'c' }]);
  check(
    '顶层 + 递归结果合并去重并保持顺序',
    mergedSearch.map((x) => x.key).join(',') === 'a,b,c' &&
      mergeSearchResults(topMerged, []) === topMerged,
    JSON.stringify(mergedSearch),
  );
} finally {
  await server.close();
}

if (failures) {
  console.error(`\n${failures} 项失败`);
  process.exit(1);
}
console.log('\n全部通过');
