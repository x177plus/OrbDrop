/**
 * 带有限重试的 fetch：只对网络层失败与临时性 HTTP 状态（408/425/429/5xx）重试。
 *
 * 每次尝试重新创建 `AbortSignal.timeout`，并允许调用方注入 fetch / sleep（单元测试用）。
 * 注意：**非幂等的 POST 不要用大 attempts 自动重试**（例如 workflow_dispatch、建 Release、
 * 传附件）——第一次其实成功但响应丢掉时，自动重试会重复创建/上传；这些调用由上层给恢复提示。
 */
export const RETRYABLE_HTTP_STATUS = new Set([408, 425, 429, 500, 502, 503, 504]);

const defaultSleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * @param {string} url
 * @param {RequestInit} init 传给 fetch 的参数（不要含 signal；每次尝试会新建）
 * @param {object} options
 * @param {number} [options.attempts=3] 总尝试次数（含首次）
 * @param {number} [options.timeoutMs=60000] 单次尝试超时
 * @param {number} [options.retryDelayMs=2000] 第 n 次重试前等 n×retryDelayMs
 * @param {Set<number>} [options.retryStatuses] 触发重试的 HTTP 状态
 * @param {boolean} [options.retryNetwork=true] 网络层异常是否重试
 * @param {Function} [options.fetchImpl=fetch]
 * @param {Function} [options.sleepImpl]
 * @param {Function} [options.onRetry] ({ attempt, attempts, reason, retryInMs })
 */
export async function fetchWithRetry(url, init = {}, options = {}) {
  const {
    attempts = 3,
    timeoutMs = 60_000,
    retryDelayMs = 2000,
    retryStatuses = RETRYABLE_HTTP_STATUS,
    retryNetwork = true,
    fetchImpl = fetch,
    sleepImpl = defaultSleep,
    onRetry,
  } = options;
  const { redirect = "follow", ...rest } = init;
  let lastError;
  for (let attempt = 1; attempt <= attempts; attempt++) {
    let res;
    try {
      res = await fetchImpl(url, { redirect, signal: AbortSignal.timeout(timeoutMs), ...rest });
    } catch (e) {
      lastError = e;
      const reason = e?.name === "TimeoutError" ? `超时（${timeoutMs}ms）` : (e?.message ?? String(e));
      if (!retryNetwork || attempt >= attempts) {
        throw Object.assign(new Error(reason), { cause: e?.cause ?? e, name: e?.name ?? "Error" });
      }
      const retryInMs = retryDelayMs * attempt;
      onRetry?.({ attempt, attempts, reason, retryInMs });
      await sleepImpl(retryInMs);
      continue;
    }
    if (retryStatuses.has(res.status) && attempt < attempts) {
      try {
        await res.body?.cancel();
      } catch {
        /* 丢弃响应体；取消失败无关紧要 */
      }
      const retryInMs = retryDelayMs * attempt;
      onRetry?.({ attempt, attempts, reason: `HTTP ${res.status}`, retryInMs });
      await sleepImpl(retryInMs);
      continue;
    }
    return res;
  }
  throw lastError;
}
