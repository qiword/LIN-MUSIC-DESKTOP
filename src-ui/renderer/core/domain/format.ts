// 纯领域函数：数字/时间等格式化（无 Vue、无 DOM、无网络、无存储依赖）。
//
// 对应 zenith-shell-app 的 `core/domain/`：纯逻辑、可单测、不反向依赖
// `core/capability` / `core/adapter` / `store`。

/** 播放数量格式化：超过 1 亿显示「x.x亿」，超过 1 万显示「x.x万」。 */
export const formatPlayCount = (num: number): string => {
  if (num > 100000000) return `${Math.trunc(num / 10000000) / 10}亿`
  if (num > 10000) return `${Math.trunc(num / 1000) / 10}万`
  return String(num)
}

/** 按屏幕宽度取字号档位（16/18/20/22）。 */
export const getFontSizeWithScreen = (screenWidth: number): number => {
  return screenWidth <= 1440
    ? 16
    : screenWidth <= 1920
      ? 18
      : screenWidth <= 2560
        ? 20
        : 22
}
