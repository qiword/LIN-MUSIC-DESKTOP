// 兼容层：`@renderer/utils/ipc` 的实现已按领域拆分到 `@renderer/core/capability/*`。
// 新代码请直接 import 对应 capability 模块；这里保留旧路径 re-export。

export { getSetting, updateSetting, onSettingChanged, getSystemFonts } from '@renderer/core/capability/setting'
export { sendInited, getEnvParams, clearEnvParamsDeeplink, onDeeplink, checkUpdate, downloadUpdate, quitUpdate, onUpdateAvailable, onUpdateError, onUpdateProgress, onUpdateDownloaded, onUpdateNotAvailable, getLastStartInfo, saveLastStartInfo, getIgnoreVersion, saveIgnoreVersion, getViewPrevState, saveViewPrevState, sendOpenAPIAction } from '@renderer/core/capability/app'
export { importUserApi, setUserApi, removeUserApi, onShowUserApiUpdateAlert, setAllowShowUserApiUpdateAlert, onUserApiStatus, getUserApiList, sendUserApiRequest, userApiRequestCancel } from '@renderer/core/capability/userApi'
export { sendPlayerStatus, savePlayInfo, getPlayInfo, getPlayerLyric, saveLyric, saveLyricEdited, removeLyricEdited, clearLyric, clearLyricEdited, getLyricRaw, clearLyricRaw, getLyricRawCount, getLyricEdited, getLyricEditedCount, onPlayerAction, setPlayerAction, setPowerSaveBlocker, onNewDesktopLyricProcess } from '@renderer/core/capability/player'
export { saveSearchHistoryList, getSearchHistoryList, saveListPositionInfo, getListPositionInfo, saveListPrevSelectId, getListPrevSelectId, saveListUpdateInfo, getListUpdateInfo, saveLeaderboardSetting, getLeaderboardSetting, saveSongListSetting, getSongListSetting, saveSearchSetting, getSearchSetting, downloadTasksGet, downloadTasksCreate, downloadTasksUpdate, downloadTasksRemove, downloadListClear } from '@renderer/core/capability/list'
export { getMusicUrl, saveMusicUrl, clearMusicUrl, getMusicUrlCount, getOtherSource, saveOtherSource, clearOtherSource, getOtherSourceCount } from '@renderer/core/capability/musicFile'
export { onThemeChange, saveTheme, removeTheme, getThemes } from '@renderer/core/capability/theme'
export { getHotKeyConfig, allHotKeys, hotKeySetEnable, hotKeySetConfig, hotKeyGetStatus, onFocus, onKeyDown, onUpdateHotkey } from '@renderer/core/capability/hotkey'
export { quitApp, closeWindow, minWindow, maxWindow, minMaxWindowToggle, showHideWindowToggle, focusWindow, setFullScreen, openDevTools, setWindowSize, setIgnoreMouseEvents, getCacheSize, clearCache } from '@renderer/core/capability/window'
export { showSelectDialog, openSaveDir, openDirInExplorer } from '@renderer/core/capability/dialog'
export { onSyncAction, sendSyncAction, getSyncServerDevices, removeSyncServerDevice } from '@renderer/core/capability/sync'
export { getUserSoundEffectEQPresetList, saveUserSoundEffectEQPresetList, getUserSoundEffectConvolutionPresetList, saveUserSoundEffectConvolutionPresetList } from '@renderer/core/capability/soundEffect'

export type { RemoveListener } from '@renderer/core/adapter/bridge'
