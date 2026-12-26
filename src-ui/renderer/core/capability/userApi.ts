// 自定义源能力门面：导入/切换/移除自定义源，转发请求与状态事件。
import { bridgeInvoke, bridgeSend, bridgeOn, bridgeOff } from '@renderer/core/adapter/bridge'
import { WIN_MAIN_RENDERER_EVENT_NAME } from '@common/ipcNames'
import type { RemoveListener } from '@renderer/core/adapter/bridge'

export const importUserApi = async(fileText: string) => {
  return bridgeInvoke<string, LX.UserApi.ImportUserApi>(WIN_MAIN_RENDERER_EVENT_NAME.import_user_api, fileText)
}

export const setUserApi = async(source: LX.UserApi.UserApiSetApiParams): Promise<void> => {
  await bridgeInvoke(WIN_MAIN_RENDERER_EVENT_NAME.set_user_api, source)
}

export const removeUserApi = async(ids: string[]) => {
  return bridgeInvoke<string[], LX.UserApi.UserApiInfo[]>(WIN_MAIN_RENDERER_EVENT_NAME.remove_user_api, ids)
}

export const onShowUserApiUpdateAlert = (listener: LX.IpcRendererEventListenerParams<LX.UserApi.UserApiUpdateInfo>): RemoveListener => {
  bridgeOn(WIN_MAIN_RENDERER_EVENT_NAME.user_api_show_update_alert, listener)
  return () => {
    bridgeOff(WIN_MAIN_RENDERER_EVENT_NAME.user_api_show_update_alert, listener)
  }
}

export const setAllowShowUserApiUpdateAlert = async(id: string, enable: boolean): Promise<void> => {
  return bridgeInvoke(WIN_MAIN_RENDERER_EVENT_NAME.user_api_set_allow_update_alert, { id, enable })
}

export const onUserApiStatus = (listener: LX.IpcRendererEventListenerParams<LX.UserApi.UserApiStatus>): RemoveListener => {
  bridgeOn(WIN_MAIN_RENDERER_EVENT_NAME.user_api_status, listener)
  return () => {
    bridgeOff(WIN_MAIN_RENDERER_EVENT_NAME.user_api_status, listener)
  }
}

export const getUserApiList = async() => {
  return bridgeInvoke<LX.UserApi.UserApiInfo[]>(WIN_MAIN_RENDERER_EVENT_NAME.get_user_api_list)
}

export const sendUserApiRequest = async({ requestKey, data }: LX.UserApi.UserApiRequestParams): Promise<any> => {
  return bridgeInvoke(WIN_MAIN_RENDERER_EVENT_NAME.request_user_api, {
    requestKey,
    data,
  })
}

export const userApiRequestCancel = (requestKey: LX.UserApi.UserApiRequestCancelParams) => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.request_user_api_cancel, requestKey)
}
