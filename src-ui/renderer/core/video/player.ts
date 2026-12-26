// 视频播放器单例：跨路由持有 `<video>` 元素与全局播放器（PlayBar）状态。
//
// 离开播放页时把 `<video>` 挪到隐藏容器（不暂停、不解绑），视频继续播放且底部
// 播放条继续控制；回到播放页再挂回舞台。只有切到别的视频才停止旧流。
import { playProgress, setMaxplayTime, setNowPlayTime } from '@renderer/store/player/playProgress'
import { isPlay, musicInfo, playMusicInfo } from '@renderer/store/player/state'
import { setAllStatus, setMusicInfo, setPlay } from '@renderer/store/player/action'
import type { PlayerMusicInfo } from '@renderer/store/player/state'
import { reactive } from '@common/utils/vueTools'
import { getPlayInfo } from './bilibili'
import type { VideoPage } from './bilibili'

export interface VideoPlayerController {
  play: () => Promise<void> | void
  pause: () => void
  currentTime: number
  duration: number
  paused: boolean
  ended: boolean
}

interface VideoEl extends VideoPlayerController {
  setAttribute: (name: string, value: string) => void
  getAttribute: (name: string) => string | null
  addEventListener: (type: string, listener: () => void) => void
}

export interface VideoPlayerInfo {
  title: string
  singer: string
  cover?: string | null
  duration: number
}

export interface OpenVideoOptions extends VideoPlayerInfo {
  bvid: string
  /** 分P cid（不传或为 0 时按单P/第 1P 处理）。 */
  cid?: number
  /** 分P 列表（多P 合集视频）；切换分P/自动下一首用。 */
  pages?: VideoPage[]
  streamUrl: string
  audioUrl: string
  outWidth: number
  outHeight: number
}

interface SavedPlayerState {
  musicInfo: PlayerMusicInfo
  playMusicInfoMusic: LX.Player.PlayMusicInfo['musicInfo'] | null
  playMusicInfoListId: string | null
  playMusicInfoTemp: boolean
  nowPlayTime: number
  maxPlayTime: number
}

let controller: VideoPlayerController | null = null
let saved: SavedPlayerState | null = null
let videoEl: (VideoEl & HTMLElement) | null = null
let videoHolder: HTMLElement | null = null
let currentBvid = ''
let currentCid = 0
let currentDuration = 0
let currentTitle = ''
let currentSinger = ''
let currentCover: string | null = null
let currentPages: VideoPage[] = []

/** 分P 列表/当前分P 的响应式状态：播放页内容导航栏与自动切P 共用。 */
export const videoPagesState = reactive<{ pages: VideoPage[]; currentCid: number }>({
  pages: [],
  currentCid: 0,
})

/** 当前视频信息快照。 */
export interface CurrentVideoInfo {
  bvid: string
  cid: number
  title: string
  author: string
  cover: string
  duration: number
}

/** 视频播放器当前状态的响应式快照（播放条收藏按钮等 UI 用）。 */
export const videoPlayerState = reactive<{ active: boolean; bvid: string; cid: number; title: string; author: string; cover: string; duration: number }>({
  active: false,
  bvid: '',
  cid: 0,
  title: '',
  author: '',
  cover: '',
  duration: 0,
})

function syncVideoPlayerState(active: boolean): void {
  videoPlayerState.active = active
  videoPlayerState.bvid = active ? currentBvid : ''
  videoPlayerState.cid = active ? currentCid : 0
  videoPlayerState.title = active ? currentTitle : ''
  videoPlayerState.author = active ? currentSinger : ''
  videoPlayerState.cover = active ? (currentCover ?? '') : ''
  videoPlayerState.duration = active ? currentDuration : 0
}

/** 当前播放器里的视频信息（未在播放返回 `None`）。 */
export const getCurrentVideoInfo = (): CurrentVideoInfo | null => {
  if (controller == null || currentBvid === '') return null
  return {
    bvid: currentBvid,
    cid: currentCid,
    title: currentTitle,
    author: currentSinger,
    cover: currentCover ?? '',
    duration: currentDuration,
  }
}

export const isVideoPlayerActive = (): boolean => controller != null

/** 当前是否已为某个视频（某个分P）打开了播放器（元素存在且未播完）。 */
export const videoIsOpenFor = (bvid: string, cid?: number): boolean => {
  if (controller == null || currentBvid !== bvid || videoEl == null || videoEl.ended) return false
  return cid == null || cid === 0 || currentCid === cid
}

/** 当前正在播的 cid（分P）。 */
export const getCurrentVideoCid = (): number => currentCid

function handleElementEvent(): void {
  const el = videoEl
  if (el == null || controller == null) return
  const time = Number(el.currentTime)
  if (Number.isFinite(time)) {
    syncVideoProgress(time, currentDuration || Number(el.duration) || 0)
  }
  syncVideoPlayState(el.paused)
}

const ensureVideoEl = (): VideoEl & HTMLElement => {
  if (videoEl != null) return videoEl
  const el = document.createElement('video') as unknown as VideoEl & HTMLElement
  el.style.setProperty('display', 'block')
  el.style.setProperty('width', '100%')
  el.style.setProperty('height', '100%')
  el.style.setProperty('object-fit', 'contain')
  const sync = (): void => {
    handleElementEvent()
  }
  el.addEventListener('timeupdate', sync)
  el.addEventListener('play', sync)
  el.addEventListener('pause', sync)
  el.addEventListener('ended', sync)
  el.addEventListener('ended', handleVideoEnded)
  videoEl = el
  return el
}

/** 视频播完：合集视频（多P）自动播放下一分P；单P 或最后一P 停止。 */
function handleVideoEnded(): void {
  if (controller == null) return
  if (currentPages.length < 2) return
  void playVideoNext(false)
}

const getHolder = (): HTMLElement => {
  if (videoHolder != null && videoHolder.parentNode != null) return videoHolder
  const holder = document.createElement('div')
  holder.setAttribute('style', 'display:none')
  videoHolder = holder
  document.body.appendChild(holder)
  return holder
}

/** 把视频挂到播放页舞台容器。 */
export const mountVideoStage = (container: HTMLElement | null): void => {
  if (container == null) return
  const el = ensureVideoEl()
  if (el.parentNode !== container) container.appendChild(el)
}

/** 离开播放页：把视频挪到隐藏容器继续播放（不暂停、不 detach）。 */
export const parkVideo = (): void => {
  if (videoEl == null) return
  const holder = getHolder()
  if (videoEl.parentNode !== holder) holder.appendChild(videoEl)
}

/** 打开/切换视频（或同一视频的不同分P）并开始播放；同一视频同一分P重复调用保持当前进度。 */
export const openVideo = (options: OpenVideoOptions): void => {
  const el = ensureVideoEl()
  const cid = options.cid ?? 0
  const sameSource = currentBvid === options.bvid && currentCid === cid
  if (controller != null && sameSource && !el.ended) {
    currentDuration = options.duration > 0 ? options.duration : currentDuration
    currentTitle = options.title
    currentSinger = options.singer
    currentCover = options.cover ?? null
    if (options.pages != null && options.pages.length) {
      currentPages = options.pages
      videoPagesState.pages = options.pages
    }
    videoPagesState.currentCid = cid
    el.setAttribute('data-duration', String(currentDuration))
    setMusicInfo({ name: options.title, singer: options.singer, pic: options.cover ?? null })
    setMaxplayTime(currentDuration)
    syncVideoPlayerState(true)
    return
  }
  // 换视频/换分P：停旧流（暂停音频/视频、停宿主解码）并恢复音乐播放器状态。
  if (controller != null) {
    try {
      controller.pause()
    } catch {}
    try {
      el.setAttribute('src', '')
    } catch {}
    detachVideoPlayer()
  }
  currentBvid = options.bvid
  currentCid = cid
  currentDuration = options.duration > 0 ? options.duration : 0
  currentTitle = options.title
  currentSinger = options.singer
  currentCover = options.cover ?? null
  currentPages = options.pages ?? []
  videoPagesState.pages = currentPages
  videoPagesState.currentCid = cid
  // 同一视频切分P 时 src 必须变化，宿主才会停旧解码流并按新流重启。
  el.setAttribute('src', cid > 0 ? `video://${options.bvid}/${cid}` : `video://${options.bvid}`)
  el.setAttribute('data-stream', options.streamUrl)
  el.setAttribute('data-audio-src', options.audioUrl)
  el.setAttribute('data-width', String(options.outWidth))
  el.setAttribute('data-height', String(options.outHeight))
  el.setAttribute('data-duration', String(currentDuration))
  attachVideoPlayer(el, {
    title: options.title,
    singer: options.singer,
    cover: options.cover ?? null,
    duration: currentDuration,
  })
  void el.play()
}

/** 当前播放器里的视频路由参数（底部播放条点击封面跳回视频播放页用）。 */
export interface VideoRouteQuery {
  bvid: string
  title: string
  author: string
  duration: string
  cover?: string
  /** 分P cid（多P 视频时带上，底部播放条跳回播放页可对上当前分P）。 */
  cid?: string
}

export const getCurrentVideoRouteQuery = (): VideoRouteQuery | null => {
  if (controller == null || currentBvid === '') return null
  const query: VideoRouteQuery = {
    bvid: currentBvid,
    title: currentTitle,
    author: currentSinger,
    duration: String(Math.round(currentDuration)),
  }
  if (currentCover != null) query.cover = currentCover
  if (currentCid > 0) query.cid = String(currentCid)
  return query
}

/** 把视频控制器接入全局播放器状态（PlayBar 显示视频信息/进度）。 */
export const attachVideoPlayer = (ctrl: VideoPlayerController, info: VideoPlayerInfo): void => {
  if (controller != null) detachVideoPlayer()
  saved = {
    musicInfo: { ...musicInfo },
    playMusicInfoMusic: playMusicInfo.musicInfo,
    playMusicInfoListId: playMusicInfo.listId,
    playMusicInfoTemp: playMusicInfo.isTempPlay,
    nowPlayTime: playProgress.nowPlayTime,
    maxPlayTime: playProgress.maxPlayTime,
  }
  controller = ctrl
  // 「临时播放」：不写回音乐进度持久化，也不触发按列表定位/收藏等音乐逻辑。
  playMusicInfo.musicInfo = null
  playMusicInfo.listId = null
  playMusicInfo.isTempPlay = true
  setMusicInfo({
    id: 'video',
    name: info.title,
    singer: info.singer,
    album: '',
    pic: info.cover ?? null,
    lrc: null,
    tlrc: null,
    rlrc: null,
    lxlrc: null,
    rawlrc: null,
  })
  setMaxplayTime(info.duration > 0 ? info.duration : 0)
  setNowPlayTime(0)
  setAllStatus('')
  setPlay(!ctrl.paused)
  syncVideoPlayerState(true)
}

/** 断开视频控制器并恢复音乐播放器原来的状态。 */
export const detachVideoPlayer = (): void => {
  if (controller == null) return
  controller = null
  syncVideoPlayerState(false)
  const prev = saved
  saved = null
  setPlay(false)
  setAllStatus('')
  if (prev == null) return
  setMusicInfo(prev.musicInfo)
  playMusicInfo.musicInfo = prev.playMusicInfoMusic
  playMusicInfo.listId = prev.playMusicInfoListId
  playMusicInfo.isTempPlay = prev.playMusicInfoTemp
  setMaxplayTime(prev.maxPlayTime)
  setNowPlayTime(Math.min(prev.nowPlayTime, prev.maxPlayTime))
}

export const playVideo = (): boolean => {
  if (controller == null) return false
  void controller.play()
  setPlay(true)
  return true
}

export const pauseVideo = (): boolean => {
  if (controller == null) return false
  controller.pause()
  setPlay(false)
  return true
}

export const toggleVideoPlay = (): boolean => {
  if (controller == null) return false
  if (controller.paused) return playVideo()
  return pauseVideo()
}

/** 同步视频 `play`/`pause` 事件到 `isPlay`（PlayBar 按钮图标）。 */
export const syncVideoPlayState = (paused: boolean): void => {
  if (controller == null) return
  setPlay(!paused)
  setAllStatus('')
}

/** 同步视频时间到条进度/时间显示（只写 store，不反向 seek）。 */
export const syncVideoProgress = (time: number, duration: number): void => {
  if (controller == null) return
  if (duration > 0 && duration !== playProgress.maxPlayTime) setMaxplayTime(duration)
  setNowPlayTime(time)
}

/** 拖动进度条/快进：视频播放时把 seek 交给视频控制器（不碰音乐音频）。 */
export const seekVideoPlayer = (time: number): boolean => {
  if (controller == null) return false
  controller.currentTime = time
  return true
}

/** 当前 `isPlay`（供热键快进快退读进度基准用）。 */
export const videoIsPlaying = (): boolean => controller != null && isPlay.value

/** 切换当前视频的分P（index 为分P列表下标）。 */
export const selectVideoPage = async(index: number): Promise<boolean> => {
  if (controller == null) return false
  return switchToPage(index)
}

/** 播放器下一首：视频模式切下一分P（手动操作 loop=true 时末页循环回首页）。 */
export const playVideoNext = async(loop = true): Promise<boolean> => {
  if (controller == null || currentPages.length < 2) return false
  const index = currentPages.findIndex(page => page.cid === currentCid)
  if (index < 0) return false
  let next = index + 1
  if (next >= currentPages.length) {
    if (!loop) return false
    next = 0
  }
  return switchToPage(next)
}

/** 播放器上一首：视频模式切上一分P（手动操作 loop=true 时首页循环到末页）。 */
export const playVideoPrev = async(loop = true): Promise<boolean> => {
  if (controller == null || currentPages.length < 2) return false
  const index = currentPages.findIndex(page => page.cid === currentCid)
  if (index < 0) return false
  let prev = index - 1
  if (prev < 0) {
    if (!loop) return false
    prev = currentPages.length - 1
  }
  return switchToPage(prev)
}

const switchToPage = async(index: number): Promise<boolean> => {
  const page = currentPages[index]
  if (page == null || page.cid === currentCid) return false
  const bvid = currentBvid
  try {
    const info = await getPlayInfo(bvid, page.cid)
    // 请求期间视频可能已关闭/切到别的视频。
    if (controller == null || currentBvid !== bvid) return false
    openVideo({
      bvid,
      cid: page.cid,
      title: currentTitle,
      singer: currentSinger,
      cover: currentCover,
      duration: page.duration > 0 ? page.duration : info.duration,
      pages: info.pages.length ? info.pages : currentPages,
      streamUrl: info.streamUrl,
      audioUrl: info.audioUrl,
      outWidth: info.outWidth,
      outHeight: info.outHeight,
    })
    return true
  } catch (err) {
    console.error('切换分P失败', err)
    return false
  }
}

/** 停止视频并恢复音乐播放器状态（点击音乐播放时调用，退出视频模式）。 */
export const stopVideoPlayer = (): void => {
  if (controller == null) return
  try {
    controller.pause()
  } catch {}
  if (videoEl != null) {
    try {
      videoEl.setAttribute('src', '')
    } catch {}
  }
  detachVideoPlayer()
  currentBvid = ''
  currentCid = 0
  currentDuration = 0
  currentTitle = ''
  currentSinger = ''
  currentCover = null
  currentPages = []
  videoPagesState.pages = []
  videoPagesState.currentCid = 0
}
