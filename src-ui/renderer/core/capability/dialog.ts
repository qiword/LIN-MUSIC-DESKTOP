// 对话框能力门面：文件选择/保存对话框、在资源管理器中定位。
import { bridgeInvoke, bridgeSend } from '@renderer/core/adapter/bridge'
import { WIN_MAIN_RENDERER_EVENT_NAME } from '@common/ipcNames'

export const showSelectDialog = async(options: Electron.OpenDialogOptions) => {
  return bridgeInvoke<Electron.OpenDialogOptions, Electron.OpenDialogReturnValue>(WIN_MAIN_RENDERER_EVENT_NAME.show_select_dialog, options)
}

/**
 * 打开保存对话框
 */

export const openSaveDir = async(options: Electron.SaveDialogOptions) => {
  return bridgeInvoke<Electron.SaveDialogOptions, Electron.SaveDialogReturnValue>(WIN_MAIN_RENDERER_EVENT_NAME.show_save_dialog, options)
}

/**
 * 在资源管理器中定位文件
 */

export const openDirInExplorer = async(path: string) => {
  return bridgeSend<string>(WIN_MAIN_RENDERER_EVENT_NAME.open_dir_in_explorer, path)
}

/**
 * 获取缓存大小
 */
