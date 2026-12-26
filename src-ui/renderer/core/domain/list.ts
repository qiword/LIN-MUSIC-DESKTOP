// 纯领域函数：歌曲列表的纯数据变换（按 id 去重等）。

/** 按 `id` 去重（保留首次出现）。 */
export const deduplicationList = <T extends LX.Music.MusicInfo>(list: T[]): T[] => {
  const ids = new Set<string>()
  return list.filter(s => {
    if (ids.has(s.id)) return false
    ids.add(s.id)
    return true
  })
}
