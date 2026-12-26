// 能力门面：Worker（`window.lx.worker`）的唯一调用入口。
//
// 对应 zenith-shell-app 的 `core/capability/*`：把「可用性 + 调用 + 返回规整」
// 收在一处。Electron 下 `worker.main`/`worker.download` 是 Comlink 的 remote
// 代理；自渲染下由 `worker_shim.js` 把 `worker.main` 换成了
// `__zenithHostInvoke("worker_main")` 的桥。两边的调用面都是「方法名 → Promise」。
//
// views/components/store/core 不再直接写 `window.lx.worker.*`，一律通过这里的
// 门面；门面只做转发与类型，不做业务判断。

import { workerMain, workerDownload } from '../adapter/bridge'

/** 简繁转换（输入 base64，输出 base64）。 */
export const langS2t = async(textBase64: string): Promise<string> => workerMain().langS2t(textBase64)

/** 播放切歌过滤（dislike / played / playerIndex）。 */
export const filterMusicList = async(params: {
  playedList: LX.Player.PlayMusicInfo[]
  listId: string
  list: Array<LX.Music.MusicInfo | LX.Download.ListItem>
  playerMusicInfo?: LX.Music.MusicInfo | LX.Download.ListItem
  dislikeInfo: Omit<LX.Dislike.DislikeInfo, 'rules'>
  isNext: boolean
}): Promise<{ filteredList: Array<LX.Music.MusicInfo | LX.Download.ListItem>, canPlayList: Array<LX.Music.MusicInfo | LX.Download.ListItem>, playerIndex: number }> => {
  return workerMain().filterMusicList(params) as Promise<{
    filteredList: Array<LX.Music.MusicInfo | LX.Download.ListItem>
    canPlayList: Array<LX.Music.MusicInfo | LX.Download.ListItem>
    playerIndex: number
  }>
}

/** 歌曲排序（name/singer/albumName/interval/source，up/down/random）。 */
export const sortListMusicInfo = async(
  list: LX.Music.MusicInfo[],
  sortType: 'up' | 'down' | 'random',
  fieldName: 'name' | 'singer' | 'albumName' | 'interval' | 'source',
  localeId: string,
): Promise<LX.Music.MusicInfo[]> => workerMain().sortListMusicInfo(list, sortType, fieldName, localeId)

/** 列表去重（可选剥离「(Live)」等变体）。 */
export const filterDuplicateMusic = async(
  list: LX.Music.MusicInfo[],
  isFilterVariant = true,
): Promise<Array<{ id: string, index: number, musicInfo: LX.Music.MusicInfo }>> => {
  return workerMain().filterDuplicateMusic(list, isFilterVariant) as Promise<Array<{ id: string, index: number, musicInfo: LX.Music.MusicInfo }>>
}

/** 列表内搜索（歌名/歌手/专辑精确命中优先 + 模糊匹配）。 */
export const searchListMusic = async(list: LX.Music.MusicInfo[], text: string): Promise<LX.Music.MusicInfo[]> => {
  return workerMain().searchListMusic(list, text)
}

/** 拖拽移动后的新列表（把 ids 挪到 position）。 */
export const createSortedList = async(list: LX.Music.MusicInfo[], position: number, ids: string[]): Promise<LX.Music.MusicInfo[]> => {
  return workerMain().createSortedList(list, position, ids)
}

/** 本地音乐文件元数据扫描（music-metadata）。 */
export const createLocalMusicInfos = async(filePaths: string[]): Promise<LX.Music.MusicInfoLocal[]> => {
  return workerMain().createLocalMusicInfos(filePaths)
}

/** 导出列表为 txt。 */
export const exportPlayListToText = async(savePath: string, lists: any[], isMerge: boolean): Promise<void> => {
  return workerMain().exportPlayListToText(savePath, lists, isMerge) as Promise<void>
}

/** 导出列表为 CSV。 */
export const exportPlayListToCSV = async(savePath: string, lists: any[], isMerge: boolean, header: string): Promise<void> => {
  return workerMain().exportPlayListToCSV(savePath, lists, isMerge, header) as Promise<void>
}

/** 本地音频文件封面。 */
export const getMusicFilePic = async(filePath: string): Promise<string> => workerMain().getMusicFilePic(filePath)

/** 本地音频文件歌词（同目录 lrc/krc 或内嵌标签）。 */
export const getMusicFileLyric = async(filePath: string): Promise<LX.Music.LyricInfo | null> => {
  return workerMain().getMusicFileLyric(filePath) as Promise<LX.Music.LyricInfo | null>
}

/** 读取 `.lxmc`/`.json` 配置档案。 */
export const readLxConfigFile = async(path: string): Promise<any> => workerMain().readLxConfigFile(path)

/** 保存配置档案（gzip JSON）。 */
export const saveLxConfigFile = async(path: string, data: any): Promise<void> => {
  return workerMain().saveLxConfigFile(path, data) as Promise<void>
}

/** 写文本文件。 */
export const saveStrToFile = async(path: string, str: string | Buffer): Promise<void> => {
  return workerMain().saveStrToFile(path, str) as Promise<void>
}

// ---- worker.download ----

/** 下载任务：创建任务元数据（下载前）。 */
export const createDownloadTasks = async(
  list: LX.Music.MusicInfoOnline[],
  quality: LX.Quality,
  fileNameFormat: string,
  qualityList: LX.QualityList,
  listId?: string,
): Promise<LX.Download.ListItem[]> => {
  return workerDownload().createDownloadTasks(list, quality, fileNameFormat, qualityList, listId)
}

/** 启动下载任务。 */
export const startDownloadTask = async(
  downloadInfo: LX.Download.ListItem,
  savePath: string,
  skipExistFile: boolean,
  callback: (action: LX.Download.DownloadTaskActions) => void,
  proxy?: { host: string, port: number },
): Promise<void> => {
  return workerDownload().startTask(downloadInfo, savePath, skipExistFile, callback as any, proxy)
}

/** 暂停下载任务。 */
export const pauseDownloadTask = async(id: string): Promise<void> => workerDownload().pauseTask(id)

/** 移除下载任务。 */
export const removeDownloadTask = async(id: string): Promise<void> => workerDownload().removeTask(id)

/** 写入下载元数据到音频文件。 */
export const writeDownloadMeta = async(info: any, lyrics: any, proxy?: { host: string, port: number }): Promise<void> => {
  return workerDownload().writeMeta(info, lyrics, proxy) as Promise<void>
}

/** 保存歌词文件。 */
export const saveDownloadLrc = async(lrcData: LX.Music.LyricInfo, info: any): Promise<void> => {
  return workerDownload().saveLrc(lrcData, info)
}

/** 更新任务下载 URL。 */
export const updateDownloadUrl = async(id: string, url: string): Promise<void> => workerDownload().updateUrl(id, url)
