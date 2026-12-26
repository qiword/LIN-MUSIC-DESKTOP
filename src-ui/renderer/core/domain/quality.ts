// 纯领域函数：播放音质选择（按歌曲可用音质与当前音源支持音质挑选）。
//
// 原位于 `core/music/utils.ts`，依赖 `qualityList` store 的单例；这里改为
// 显式传入 `qualityList`，函数变纯、可单测，也不再依赖 store 模块。

export const TRY_QUALITYS_LIST = ['flac24bit', 'flac', '320k'] as const
type TryQualityType = typeof TRY_QUALITYS_LIST[number]

/**
 * 根据用户偏好的高音质档位，返回目标音质；没有更高档位可用时回退 128k。
 *
 * @param highQuality 用户设置的播放音质
 * @param musicInfo 在线歌曲信息（含 `meta._qualitys`）
 * @param qualityList 当前音源支持的音质表（`source → 音质数组`）
 */
export const getPlayQuality = (
  highQuality: LX.Quality,
  musicInfo: LX.Music.MusicInfoOnline,
  qualityList: LX.QualityList,
): LX.Quality => {
  let type: LX.Quality = '128k'
  if (TRY_QUALITYS_LIST.includes(highQuality as TryQualityType)) {
    const list = qualityList[musicInfo.source]

    const t = TRY_QUALITYS_LIST
      .slice(TRY_QUALITYS_LIST.indexOf(highQuality as TryQualityType))
      .find(q => musicInfo.meta._qualitys[q] && list?.includes(q))

    if (t) type = t
  }
  return type
}
