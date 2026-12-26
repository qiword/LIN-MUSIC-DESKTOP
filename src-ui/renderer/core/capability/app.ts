// 应用能力门面：启动参数、深链、更新检查、上次启动信息、忽略版本、视图状态。
import { bridgeInvoke, bridgeSend, bridgeOn, bridgeOff } from '@renderer/core/adapter/bridge'
import { WIN_MAIN_RENDERER_EVENT_NAME, CMMON_EVENT_NAME } from '@common/ipcNames'
import { DATA_KEYS, DEFAULT_SETTING } from '@common/constants'
import { type ProgressInfo, type UpdateDownloadedEvent, type UpdateInfo } from 'electron-updater'
import type { RemoveListener } from '@renderer/core/adapter/bridge'

export const sendInited = () => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.inited)
}

export const getEnvParams = async() => {
  return bridgeInvoke<LX.EnvParams>(CMMON_EVENT_NAME.get_env_params)
}

export const clearEnvParamsDeeplink = () => {
  bridgeSend(CMMON_EVENT_NAME.clear_env_params_deeplink)
}

export const onDeeplink = (listener: LX.IpcRendererEventListenerParams<string>): RemoveListener => {
  bridgeOn(CMMON_EVENT_NAME.deeplink, listener)
  return () => {
    bridgeOff(CMMON_EVENT_NAME.deeplink, listener)
  }
}

export const checkUpdate = () => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.update_check)
}

export const downloadUpdate = () => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.update_download_update)
}

export const quitUpdate = () => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.quit_update)
}

export const onUpdateAvailable = (listener: LX.IpcRendererEventListenerParams<UpdateInfo>): RemoveListener => {
  bridgeOn(WIN_MAIN_RENDERER_EVENT_NAME.update_available, listener)
  return () => {
    bridgeOff(WIN_MAIN_RENDERER_EVENT_NAME.update_available, listener)
  }
}

export const onUpdateError = (listener: LX.IpcRendererEventListenerParams<string>): RemoveListener => {
  bridgeOn(WIN_MAIN_RENDERER_EVENT_NAME.update_error, listener)
  return () => {
    bridgeOff(WIN_MAIN_RENDERER_EVENT_NAME.update_error, listener)
  }
}

export const onUpdateProgress = (listener: LX.IpcRendererEventListenerParams<ProgressInfo>): RemoveListener => {
  bridgeOn(WIN_MAIN_RENDERER_EVENT_NAME.update_progress, listener)
  return () => {
    bridgeOff(WIN_MAIN_RENDERER_EVENT_NAME.update_progress, listener)
  }
}

export const onUpdateDownloaded = (listener: LX.IpcRendererEventListenerParams<UpdateDownloadedEvent>): RemoveListener => {
  bridgeOn(WIN_MAIN_RENDERER_EVENT_NAME.update_downloaded, listener)
  return () => {
    bridgeOff(WIN_MAIN_RENDERER_EVENT_NAME.update_downloaded, listener)
  }
}

export const onUpdateNotAvailable = (listener: LX.IpcRendererEventListenerParams<UpdateInfo>): RemoveListener => {
  bridgeOn(WIN_MAIN_RENDERER_EVENT_NAME.update_not_available, listener)
  return () => {
    bridgeOff(WIN_MAIN_RENDERER_EVENT_NAME.update_not_available, listener)
  }
}

export const getLastStartInfo = async() => {
  return bridgeInvoke<string, string | null>(WIN_MAIN_RENDERER_EVENT_NAME.get_data, DATA_KEYS.lastStartInfo)
}

export const saveLastStartInfo = (version: string) => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.save_data, {
    path: DATA_KEYS.lastStartInfo,
    data: version,
  })
}

export const getIgnoreVersion = async() => {
  return bridgeInvoke<string, string | null>(WIN_MAIN_RENDERER_EVENT_NAME.get_data, DATA_KEYS.ignoreVersion)
}

export const saveIgnoreVersion = (version: string) => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.save_data, {
    path: DATA_KEYS.ignoreVersion,
    data: version,
  })
}

export const getViewPrevState = async() => {
  return (await bridgeInvoke<string, typeof DEFAULT_SETTING['viewPrevState']>(WIN_MAIN_RENDERER_EVENT_NAME.get_data, DATA_KEYS.viewPrevState)) ?? { ...DEFAULT_SETTING.viewPrevState }
}

export const saveViewPrevState = (state: typeof DEFAULT_SETTING['viewPrevState']) => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.save_data, {
    path: DATA_KEYS.viewPrevState,
    data: state,
  })
}

export const sendOpenAPIAction = async(action: LX.OpenAPI.Actions) => {
  return bridgeInvoke<LX.OpenAPI.Actions, LX.OpenAPI.Status>(WIN_MAIN_RENDERER_EVENT_NAME.open_api_action, action)
}
