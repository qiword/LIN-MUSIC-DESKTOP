// 纯领域函数：跨源歌曲匹配（换源时从多个音源的搜索结果里挑最像的那首）。
//
// 从 `utils/musicSdk/index.js` 的 `findMusic` 中抽出的匹配算法（无网络、无 store）：
// 先按「歌名+歌手+时长」精确/包含匹配，再按一组权重条件排序。调用方负责
// 发请求拿到 `lists`，这里只做纯计算。

import { versionChars } from './versionChars'

const singersRxp = /、|&|;|；|\/|,|，|\|/

const sortSingle = (singer: string) => singersRxp.test(singer)
  ? singer.split(singersRxp).sort((a, b) => a.localeCompare(b)).join('、')
  : (singer || '')

const getIntv = (interval: string) => {
  if (!interval) return 0
  const intvArr = interval.split(':')
  let intv = 0
  let unit = 1
  while (intvArr.length) {
    intv += parseInt(intvArr.pop()!) * unit
    unit *= 60
  }
  return intv
}

const trimStr = (str: any) => typeof str == 'string' ? str.trim() : (str || '')

const filterStr = (str: any) => typeof str == 'string'
  ? str.replace(/\s|'|\.|,|，|&|"|、|\(|\)|（|）|`|~|-|<|>|\||\/|\]|\[|!|！/g, '')
  : String(str || '')

export interface MusicMatchTarget {
  name: string
  singer: string
  albumName: string
  interval: string
}

export interface MusicMatchCandidate {
  name?: string | null
  singer?: string
  albumName?: string
  interval?: string
  source?: string
  [key: string]: any
}

/**
 * 从各音源的搜索结果里挑出与目标最匹配的歌曲，并按匹配度排序。
 *
 * @param lists 各源搜索返回的歌曲列表（每个元素是 `{ list: [...] }`）
 * @param target 目标歌曲的字段（name/singer/albumName/interval）
 * @returns 按匹配度从高到低排好的候选列表
 */
export const matchMusicCandidates = (
  lists: Array<{ list: MusicMatchCandidate[] }>,
  target: MusicMatchTarget,
): MusicMatchCandidate[] => {
  const { name, singer, albumName, interval } = target

  const sortMusic = (arr: MusicMatchCandidate[], callback: (item: MusicMatchCandidate) => boolean) => {
    const tempResult: MusicMatchCandidate[] = []
    for (let i = arr.length - 1; i > -1; i--) {
      const item = arr[i]
      if (callback(item)) {
        delete item.fSinger
        delete item.fMusicName
        delete item.fAlbumName
        delete item.fInterval
        tempResult.push(item)
        arr.splice(i, 1)
      }
    }
    tempResult.reverse()
    return tempResult
  }

  const fMusicName = filterStr(name).toLowerCase()
  const fSinger = filterStr(sortSingle(singer)).toLowerCase()
  const fAlbumName = filterStr(albumName).toLowerCase()
  const fInterval = getIntv(interval)

  const isEqualsInterval = (intv: number) => Math.abs((fInterval || intv) - (intv || fInterval)) <= 5
  const isEqualsVersionMusicNameChar = (n: string) => {
    for (const char of versionChars) {
      if (n.includes(char) != fMusicName.includes(char)) return false
    }
    return true
  }
  const isIncludesName = (n: string) => (fMusicName.includes(n) || n.includes(fMusicName)) && isEqualsVersionMusicNameChar(n)
  const isIncludesSinger = (s: string) => fSinger ? (fSinger.includes(s) || s.includes(fSinger)) : true
  const isEqualsAlbum = (a: string) => fAlbumName ? fAlbumName == a : true

  const result = lists.map(source => {
    for (const item of source.list) {
      item.name = trimStr(item.name)
      item.singer = trimStr(item.singer)
      item.fSinger = filterStr(sortSingle(item.singer!).toLowerCase())
      item.fMusicName = filterStr(String(item.name ?? '').toLowerCase())
      item.fAlbumName = filterStr(String(item.albumName ?? '').toLowerCase())
      item.fInterval = getIntv(item.interval ?? '')
      if (!isEqualsInterval(item.fInterval)) {
        item.name = null
        continue
      }
      if (item.fMusicName == fMusicName && isIncludesSinger(item.fSinger)) return item
    }
    for (const item of source.list) {
      if (item.name == null) continue
      if (item.fSinger == fSinger && isIncludesName(item.fMusicName)) return item
    }
    for (const item of source.list) {
      if (item.name == null) continue
      if (isEqualsAlbum(item.fAlbumName) && isIncludesSinger(item.fSinger) && isIncludesName(item.fMusicName)) return item
    }
    return null
  }).filter((s): s is MusicMatchCandidate => s != null)

  const newResult: MusicMatchCandidate[] = []
  if (result.length) {
    newResult.push(...sortMusic(result, item => item.fSinger == fSinger && item.fMusicName == fMusicName && item.interval == interval))
    newResult.push(...sortMusic(result, item => item.fMusicName == fMusicName && item.fSinger == fSinger && item.fAlbumName == fAlbumName))
    newResult.push(...sortMusic(result, item => item.fSinger == fSinger && item.fMusicName == fMusicName))
    newResult.push(...sortMusic(result, item => item.fMusicName == fMusicName && item.interval == interval))
    newResult.push(...sortMusic(result, item => item.fSinger == fSinger && item.interval == interval))
    newResult.push(...sortMusic(result, item => item.interval == interval))
    newResult.push(...sortMusic(result, item => item.fMusicName == fMusicName))
    newResult.push(...sortMusic(result, item => item.fSinger == fSinger))
    newResult.push(...sortMusic(result, item => item.fAlbumName == fAlbumName))
    for (const item of result) {
      delete item.fSinger
      delete item.fMusicName
      delete item.fAlbumName
      delete item.fInterval
    }
    newResult.push(...result)
  }
  return newResult
}
