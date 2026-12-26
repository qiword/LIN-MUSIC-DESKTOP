// 音乐文件能力门面：歌曲 URL/封面缓存与换源缓存。
import { bridgeInvoke } from '@renderer/core/adapter/bridge'
import { WIN_MAIN_RENDERER_EVENT_NAME } from '@common/ipcNames'

export const getMusicUrl = async(musicInfo: LX.Music.MusicInfo, type: LX.Quality): Promise<string> => {
  return bridgeInvoke<string, string>(WIN_MAIN_RENDERER_EVENT_NAME.get_music_url, `${musicInfo.id}_${type}`)
}

/**
 * 缓存歌曲URL
 * @param musicInfo 歌曲信息
 * @param type URL音质
 * @param url 歌曲URL
 */

export const saveMusicUrl = async(musicInfo: LX.Music.MusicInfo, type: LX.Quality, url: string) => {
  await bridgeInvoke<LX.Music.MusicUrlInfo>(WIN_MAIN_RENDERER_EVENT_NAME.save_music_url, {
    id: `${musicInfo.id}_${type}`,
    url,
  })
}
/**
 * 清理所有缓存的歌曲URL
 */

export const clearMusicUrl = async() => {
  await bridgeInvoke(WIN_MAIN_RENDERER_EVENT_NAME.clear_music_url)
}

export const getMusicUrlCount = async() => {
  return bridgeInvoke<number>(WIN_MAIN_RENDERER_EVENT_NAME.get_music_url_count)
}

/**
 * 退出应用
 */

export const getOtherSource = async(id: string): Promise<LX.Music.MusicInfoOnline[]> => {
  return bridgeInvoke<string, LX.Music.MusicInfoOnline[]>(WIN_MAIN_RENDERER_EVENT_NAME.get_other_source, id)
}

export const saveOtherSource = async(id: string, sourceInfo: LX.Music.MusicInfoOnline[]) => {
  await bridgeInvoke<LX.Music.MusicInfoOtherSourceSave>(WIN_MAIN_RENDERER_EVENT_NAME.save_other_source, {
    id,
    list: sourceInfo,
  })
}

export const clearOtherSource = async() => {
  await bridgeInvoke(WIN_MAIN_RENDERER_EVENT_NAME.clear_other_source)
}

export const getOtherSourceCount = async() => {
  return bridgeInvoke<number>(WIN_MAIN_RENDERER_EVENT_NAME.get_other_source_count)
}
