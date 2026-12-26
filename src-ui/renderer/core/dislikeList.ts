// import { toRaw } from '@common/utils/vueTools'
import { DISLIKE_EVENT_NAME } from '@common/ipcNames'
import { bridgeInvoke, bridgeOn } from '@renderer/core/adapter/bridge'
import { action } from '@renderer/store/dislikeList'

export const initDislikeInfo = async() => {
  action.initDislikeInfo(await bridgeInvoke<LX.Dislike.DislikeInfo>(DISLIKE_EVENT_NAME.get_dislike_music_infos))
}

export const hasDislike = (info: LX.Music.MusicInfo | LX.Download.ListItem | null) => {
  if (!info) return false
  return action.hasDislike(info)
}

export const addDislikeInfo = async(infos: LX.Dislike.DislikeMusicInfo[]) => {
  await bridgeInvoke(DISLIKE_EVENT_NAME.add_dislike_music_infos, infos)
}

export const overwirteDislikeInfo = async(rules: string) => {
  await bridgeInvoke(DISLIKE_EVENT_NAME.overwrite_dislike_music_infos, rules)
}

export const clearDislikeInfo = async() => {
  await bridgeInvoke(DISLIKE_EVENT_NAME.clear_dislike_music_infos)
}


const noop = () => {}

export const registerRemoteDislikeAction = (onListChanged: (listIds: string[]) => void = noop) => {
  const add_dislike_music_infos = ({ params: datas }: LX.IpcRendererEventParams<LX.Dislike.DislikeMusicInfo[]>) => {
    action.addDislikeInfo(datas)
  }
  const overwrite_dislike_music_infos = ({ params: datas }: LX.IpcRendererEventParams<LX.Dislike.DislikeRules>) => {
    action.overwirteDislikeInfo(datas)
  }
  const clear_dislike_music_infos = () => {
    return action.clearDislikeInfo()
  }

  const offAdd = bridgeOn(DISLIKE_EVENT_NAME.add_dislike_music_infos, add_dislike_music_infos as any)
  const offOverwrite = bridgeOn(DISLIKE_EVENT_NAME.overwrite_dislike_music_infos, overwrite_dislike_music_infos as any)
  const offClear = bridgeOn(DISLIKE_EVENT_NAME.clear_dislike_music_infos, clear_dislike_music_infos as any)

  return () => {
    offAdd()
    offOverwrite()
    offClear()
  }
}
