// 列表能力门面：列表滚动位置/选中项/更新信息、搜索历史、榜单/歌单/搜索设置、下载任务持久化。
import { bridgeInvoke, bridgeSend } from '@renderer/core/adapter/bridge'
import { WIN_MAIN_RENDERER_EVENT_NAME } from '@common/ipcNames'
import { DATA_KEYS, DEFAULT_SETTING } from '@common/constants'
import type { VideoFavoriteItem } from '@renderer/core/video/favorites'

export const saveSearchHistoryList = (list: LX.List.SearchHistoryList) => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.save_data, {
    path: DATA_KEYS.searchHistoryList,
    data: list,
  })
}

export const getSearchHistoryList = async() => {
  return bridgeInvoke<string, string[] | null>(WIN_MAIN_RENDERER_EVENT_NAME.get_data, DATA_KEYS.searchHistoryList)
}

export const saveListPositionInfo = (listPosition: LX.List.ListPositionInfo) => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.save_data, {
    path: DATA_KEYS.listScrollPosition,
    data: listPosition,
  })
}

export const getListPositionInfo = async() => {
  return bridgeInvoke<string, LX.List.ListPositionInfo | null>(WIN_MAIN_RENDERER_EVENT_NAME.get_data, DATA_KEYS.listScrollPosition)
}

export const saveListPrevSelectId = (listPosition: string | null) => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.save_data, {
    path: DATA_KEYS.listPrevSelectId,
    data: listPosition,
  })
}

export const getListPrevSelectId = async() => {
  return bridgeInvoke<string, string | null>(WIN_MAIN_RENDERER_EVENT_NAME.get_data, DATA_KEYS.listPrevSelectId)
}

export const saveListUpdateInfo = (listPosition: LX.List.ListUpdateInfo) => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.save_data, {
    path: DATA_KEYS.listUpdateInfo,
    data: listPosition,
  })
}

export const getListUpdateInfo = async() => {
  return bridgeInvoke<string, LX.List.ListUpdateInfo | null>(WIN_MAIN_RENDERER_EVENT_NAME.get_data, DATA_KEYS.listUpdateInfo)
}

export const saveLeaderboardSetting = (source: typeof DEFAULT_SETTING['leaderboard']) => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.save_data, {
    path: DATA_KEYS.leaderboardSetting,
    data: source,
  })
}

export const getLeaderboardSetting = async() => {
  return (await bridgeInvoke<string, typeof DEFAULT_SETTING['leaderboard']>(WIN_MAIN_RENDERER_EVENT_NAME.get_data, DATA_KEYS.leaderboardSetting)) ?? { ...DEFAULT_SETTING.leaderboard }
}

export const saveSongListSetting = (setting: typeof DEFAULT_SETTING['songList']) => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.save_data, {
    path: DATA_KEYS.songListSetting,
    data: setting,
  })
}

export const getSongListSetting = async() => {
  return (await bridgeInvoke<string, typeof DEFAULT_SETTING['songList']>(WIN_MAIN_RENDERER_EVENT_NAME.get_data, DATA_KEYS.songListSetting)) ?? { ...DEFAULT_SETTING.songList }
}

export const saveSearchSetting = (setting: typeof DEFAULT_SETTING['search']) => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.save_data, {
    path: DATA_KEYS.searchSetting,
    data: setting,
  })
}

export const getSearchSetting = async() => {
  return (await bridgeInvoke<string, typeof DEFAULT_SETTING['search']>(WIN_MAIN_RENDERER_EVENT_NAME.get_data, DATA_KEYS.searchSetting)) ?? { ...DEFAULT_SETTING.search }
}

export const downloadTasksGet = async() => {
  return bridgeInvoke<LX.Download.ListItem[]>(WIN_MAIN_RENDERER_EVENT_NAME.download_list_get)
}

export const downloadTasksCreate = async(list: LX.Download.ListItem[], addMusicLocationType: LX.AddMusicLocationType) => {
  return bridgeInvoke<LX.Download.saveDownloadMusicInfo>(WIN_MAIN_RENDERER_EVENT_NAME.download_list_add, {
    list,
    addMusicLocationType,
  })
}

export const downloadTasksUpdate = async(list: LX.Download.ListItem[]) => {
  return bridgeInvoke<LX.Download.ListItem[]>(WIN_MAIN_RENDERER_EVENT_NAME.download_list_update, list)
}

export const downloadTasksRemove = async(ids: string[]) => {
  return bridgeInvoke<string[]>(WIN_MAIN_RENDERER_EVENT_NAME.download_list_remove, ids)
}

export const downloadListClear = async() => {
  return bridgeInvoke(WIN_MAIN_RENDERER_EVENT_NAME.download_list_clear)
}

export const saveVideoFavorites = (list: VideoFavoriteItem[]) => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.save_data, {
    path: DATA_KEYS.videoFavorites,
    data: list,
  })
}

export const getVideoFavorites = async() => {
  return bridgeInvoke<string, VideoFavoriteItem[] | null>(WIN_MAIN_RENDERER_EVENT_NAME.get_data, DATA_KEYS.videoFavorites)
}
