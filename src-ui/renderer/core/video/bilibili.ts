// 在线视频数据层：B 站公开 Web API（接口形态与请求头参考 bilibili-linux 的抓取约定）。
//
// 只做「拉列表 + 归一化」；当前运行时（zenith-runtime）没有 <video> 解码与合成
// 管线，视频点击后由宿主在系统浏览器打开（见 `views/Video`）。
import CryptoJS from 'crypto-js'
import { httpFetch } from '@renderer/utils/request'

export interface VideoItem {
  /** 稳定 id（bvid） */
  id: string
  title: string
  author: string
  cover: string
  /** 时长（秒） */
  duration: number
  /** 播放量 */
  play: number
  /** B 站视频页地址 */
  url: string
}

export interface VideoListResult {
  list: VideoItem[]
  page: number
  hasMore: boolean
}

/** 视频分P（音乐合集视频里每个分P 一首歌）。 */
export interface VideoPage {
  page: number
  cid: number
  title: string
  duration: number
}

const API_BASE = 'https://api.bilibili.com'
const PAGE_SIZE = 20
const BASE_HEADERS: Record<string, string> = {
  'User-Agent': 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36',
  Referer: 'https://www.bilibili.com/',
}

interface BiliResponse<T> {
  code: number
  message?: string
  data?: T
}

interface RawVideo {
  bvid?: string
  aid?: number
  pic?: string
  title?: string
  author?: string
  owner?: { name?: string }
  duration?: number | string
  stat?: { view?: number }
  play?: number
  /** 推荐流条目类型：av=普通视频，ad=广告等。 */
  goto?: string
}

interface RawListData {
  list?: RawVideo[]
  result?: RawVideo[]
  item?: RawVideo[]
  numPages?: number
}

let buvid3: string | null = null

const requestJson = async<T>(url: string, headers: Record<string, string> = {}): Promise<T> => {
  const options = { method: 'get', headers: { ...BASE_HEADERS, ...headers } }
  const request = httpFetch(url, options) as unknown as { promise: Promise<unknown> }
  const response = await request.promise
  const body = (response as { body?: BiliResponse<T> } | null)?.body
  if (body == null || typeof body !== 'object') throw new Error('视频接口没有返回 JSON')
  if (body.code !== 0) throw new Error(body.message ?? `视频接口返回错误（${body.code}）`)
  return body.data as T
}

// 搜索接口需要 buvid3 Cookie，否则会被 B 站拦截（-412 / 出错页）。
// 参考 bilibili-linux 的抓取约定：取一次分型 ID 并复用。
const getBuvid3 = async(): Promise<string> => {
  if (buvid3 != null) return buvid3
  const data = await requestJson<{ b_3?: string }>(`${API_BASE}/x/frontend/finger/spi`)
  buvid3 = data?.b_3 ?? ''
  return buvid3
}

// WBI 签名（web-interface/wbi/* 接口必需）：从 nav 接口取 img_key/sub_key，
// 按固定置换表生成 mixinKey，再对排序后的参数串 + mixinKey 求 md5 得 w_rid。
const WBI_MIXIN_KEY_ENC_TAB = [
  46, 47, 18, 2, 53, 8, 23, 32, 15, 50, 10, 31, 58, 3, 45, 35,
  27, 43, 5, 49, 33, 9, 42, 19, 29, 28, 14, 39, 12, 38, 41, 13,
  37, 48, 7, 16, 24, 55, 40, 61, 26, 17, 0, 1, 60, 51, 30, 4,
  22, 25, 54, 21, 56, 59, 6, 63, 57, 62, 11, 36, 20, 34, 44, 52,
]
let wbiMixinKey: string | null = null

const getWbiMixinKey = async(): Promise<string> => {
  if (wbiMixinKey != null) return wbiMixinKey
  // nav 未登录时 code=-101 但 data.wbi_img 仍可用，这里不走 requestJson 的 code 校验。
  const request = httpFetch(`${API_BASE}/x/web-interface/nav`, {
    method: 'get',
    headers: BASE_HEADERS,
  }) as unknown as { promise: Promise<unknown> }
  const response = await request.promise
  const body = (response as { body?: { data?: { wbi_img?: { img_url?: string; sub_url?: string } } } } | null)?.body
  const imgUrl = body?.data?.wbi_img?.img_url ?? ''
  const subUrl = body?.data?.wbi_img?.sub_url ?? ''
  const keyOf = (url: string) => url.slice(url.lastIndexOf('/') + 1).split('.')[0]
  const orig = `${keyOf(imgUrl)}${keyOf(subUrl)}`
  if (orig.length < 64) throw new Error('获取 WBI 签名密钥失败')
  wbiMixinKey = WBI_MIXIN_KEY_ENC_TAB.map(i => orig[i] ?? '').join('').slice(0, 32)
  return wbiMixinKey
}

const signWbiQuery = async(params: Record<string, string | number>): Promise<string> => {
  const mixinKey = await getWbiMixinKey()
  const signed: Record<string, string> = { wts: String(Math.floor(Date.now() / 1000)) }
  for (const key of Object.keys(params)) signed[key] = String(params[key])
  const query = Object.keys(signed)
    .sort()
    .map((key) => {
      const value = signed[key].replace(/[!'()*]/g, '')
      return `${encodeURIComponent(key)}=${encodeURIComponent(value)}`
    })
    .join('&')
  const wRid = CryptoJS.MD5(`${query}${mixinKey}`).toString()
  return `${query}&w_rid=${wRid}`
}

const normalizeCover = (url?: string): string => {
  if (!url) return ''
  if (url.startsWith('//')) return `https:${url}`
  if (url.startsWith('http://')) return `https://${url.slice('http://'.length)}`
  return url
}

const decodeText = (text?: string): string => {
  return (text ?? '')
    .replace(/<[^>]+>/g, '')
    .replace(/&amp;/g, '&')
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
}

// 热门/排行榜给的是秒数；搜索接口给的是 `417:2`（分:秒）或 `1:02:03`（时:分:秒）。
const parseDuration = (value: number | string | undefined): number => {
  if (typeof value === 'number') return Number.isFinite(value) && value > 0 ? value : 0
  if (typeof value !== 'string' || !value) return 0
  const parts = value.split(':').map(Number)
  if (parts.length === 0 || parts.some(part => !Number.isFinite(part))) return 0
  let seconds = 0
  for (const part of parts) seconds = seconds * 60 + part
  return seconds > 0 ? Math.round(seconds) : 0
}

const normalizeVideo = (raw: RawVideo): VideoItem | null => {
  const bvid = raw.bvid ?? (raw.aid != null ? `av${raw.aid}` : '')
  if (!bvid) return null
  const title = decodeText(raw.title).trim()
  if (!title) return null
  return {
    id: bvid,
    title,
    author: decodeText(raw.author ?? raw.owner?.name).trim(),
    cover: normalizeCover(raw.pic),
    duration: parseDuration(raw.duration),
    play: raw.play ?? raw.stat?.view ?? 0,
    url: `https://www.bilibili.com/video/${bvid}`,
  }
}

const normalizeList = (rawList?: RawVideo[]): VideoItem[] => {
  const list: VideoItem[] = []
  for (const raw of rawList ?? []) {
    const item = normalizeVideo(raw)
    if (item != null) list.push(item)
  }
  return list
}

/** 首页推荐流（wbi/index/top/feed/rcmd，按 fresh_idx 翻页；过滤非 av 条目）。 */
export const getRecommendVideos = async(page = 1): Promise<VideoListResult> => {
  const query = await signWbiQuery({
    web_location: '1430650',
    y_num: '5',
    fresh_type: '4',
    feed_version: 'V8',
    fresh_idx_1h: '1',
    fetch_row: '1',
    fresh_idx: String(page),
    brush: '0',
    homepage_ver: '1',
    ps: String(PAGE_SIZE),
    last_y_num: '5',
    screen: '1920x1080',
    seo_info: '',
    last_showlist: '',
    is_feed_plus: '1',
  })
  const buvid = await getBuvid3()
  const headers: Record<string, string> = { Referer: 'https://www.bilibili.com/' }
  if (buvid) headers.Cookie = `buvid3=${buvid}`
  const data = await requestJson<RawListData>(
    `${API_BASE}/x/web-interface/wbi/index/top/feed/rcmd?${query}`,
    headers,
  )
  const rawItems = data?.item ?? []
  const list = normalizeList(rawItems.filter(raw => raw.goto == null || raw.goto === 'av'))
  return { list, page, hasMore: rawItems.length > 0 }
}

/** 音乐区（B 站分区 rid=3）热门排行（单页，不分页）；需要 buvid3 Cookie，否则会被风控（-352）。 */
export const getMusicZoneVideos = async(): Promise<VideoListResult> => {
  const buvid = await getBuvid3()
  const headers: Record<string, string> = { Referer: 'https://www.bilibili.com/' }
  if (buvid) headers.Cookie = `buvid3=${buvid}`
  const data = await requestJson<RawListData>(
    `${API_BASE}/x/web-interface/ranking/v2?rid=3&type=all`,
    headers,
  )
  const list = normalizeList(data?.list).filter(item => item.duration >= 60)
  return { list, page: 1, hasMore: false }
}

/** 视频搜索（关键字为空时返回空列表）。 */
export const searchVideos = async(keyword: string, page = 1): Promise<VideoListResult> => {
  const query = keyword.trim()
  if (!query) return { list: [], page: 1, hasMore: false }
  const buvid = await getBuvid3()
  const headers: Record<string, string> = { Referer: 'https://search.bilibili.com/' }
  if (buvid) headers.Cookie = `buvid3=${buvid}`
  const url = `${API_BASE}/x/web-interface/search/type?search_type=video&keyword=${encodeURIComponent(query)}&page=${page}&page_size=${PAGE_SIZE}`
  const data = await requestJson<RawListData>(url, headers)
  const list = normalizeList(data?.result)
  const numPages = data?.numPages ?? 0
  return { list, page, hasMore: numPages > 0 ? page < numPages : list.length >= PAGE_SIZE }
}

/// 播放信息：解析后的视频流 / 音频流地址与自渲染输出尺寸。
export interface VideoPlayInfo {
  /** 视频流地址（DASH video baseUrl）。 */
  streamUrl: string
  /** 音频流地址（DASH audio baseUrl；无音轨时为空串）。 */
  audioUrl: string
  /** 视频流原始尺寸。 */
  width: number
  height: number
  /** 自渲染解码输出尺寸（宽度上限 640，偶数对齐）。 */
  outWidth: number
  outHeight: number
  /** 总时长（秒）。 */
  duration: number
  /** 本次解析选中的分P cid。 */
  cid: number
  /** 分P 列表（单P 视频为空数组或 1 项）。 */
  pages: VideoPage[]
}

interface RawDashStream {
  id?: number
  baseUrl?: string
  base_url?: string
  bandwidth?: number
  width?: number
  height?: number
  codecs?: string
}

interface RawPlayData {
  dash?: { video?: RawDashStream[]; audio?: RawDashStream[] }
}

interface RawPage {
  page?: number
  cid?: number
  part?: string
  duration?: number
}

interface RawViewData {
  cid?: number
  duration?: number
  pages?: RawPage[]
}

const MAX_OUT_WIDTH = 640

const fitOutputSize = (width: number, height: number): { outWidth: number; outHeight: number } => {
  const srcW = width > 0 ? width : 640
  const srcH = height > 0 ? height : 360
  const even = (value: number): number => Math.max(2, Math.floor(value / 2) * 2)
  const outWidth = even(Math.min(MAX_OUT_WIDTH, srcW))
  const outHeight = even(Math.round((outWidth * srcH) / srcW))
  return { outWidth, outHeight }
}

/** 解析一个视频的播放信息（B 站 Web 接口：view → cid → playurl DASH）。
 *  `pageCid` 不传时播 view.cid（第 1 P）；传了则播对应分P。
 *  返回 `pages`（分P 列表）供播放页的「内容导航栏」使用。 */
export const getPlayInfo = async(bvid: string, pageCid?: number): Promise<VideoPlayInfo> => {
  const view = await requestJson<RawViewData>(`${API_BASE}/x/web-interface/view?bvid=${encodeURIComponent(bvid)}`)
  const pages: VideoPage[] = []
  for (const raw of view?.pages ?? []) {
    const page = raw.page ?? pages.length + 1
    const cid = raw.cid ?? 0
    if (!cid) continue
    pages.push({
      page,
      cid,
      title: decodeText(raw.part).trim() || `${page}P`,
      duration: raw.duration ?? 0,
    })
  }
  const selected = pages.find(page => page.cid === (pageCid != null && pageCid > 0 ? pageCid : view?.cid)) ?? null
  const cid = selected?.cid ?? view?.cid ?? 0
  if (!cid) throw new Error('未获取到视频信息')
  const play = await requestJson<RawPlayData>(
    `${API_BASE}/x/player/playurl?bvid=${encodeURIComponent(bvid)}&cid=${cid}&qn=32&fnval=16&fourk=1`,
  )
  const videos = play?.dash?.video ?? []
  if (!videos.length) throw new Error('该视频没有可播放的视频流')
  const sortedVideo = videos.slice().sort((a, b) => (b.bandwidth ?? 0) - (a.bandwidth ?? 0))
  const video = sortedVideo[0]
  const streamUrl = video?.baseUrl ?? video?.base_url ?? ''
  if (!streamUrl) throw new Error('视频流地址为空')
  const audios = play?.dash?.audio ?? []
  // 播放宿主用 Symphonia 解码，只支持 AAC-LC（mp4a.40.2）；
  // B 站音乐区的低码率流常为 HE-AAC（mp4a.40.5）会解码失败，所以优先选 AAC-LC。
  const sortedAudio = audios.slice().sort((a, b) => {
    const aLc = (a.codecs ?? '').startsWith('mp4a.40.2') ? 0 : 1
    const bLc = (b.codecs ?? '').startsWith('mp4a.40.2') ? 0 : 1
    if (aLc !== bLc) return aLc - bLc
    return (a.bandwidth ?? 0) - (b.bandwidth ?? 0)
  })
  const audio = sortedAudio[0]
  const audioUrl = audio?.baseUrl ?? audio?.base_url ?? ''
  const width = video?.width ?? 0
  const height = video?.height ?? 0
  const { outWidth, outHeight } = fitOutputSize(width, height)
  return {
    streamUrl,
    audioUrl,
    width,
    height,
    outWidth,
    outHeight,
    duration: selected?.duration || view?.duration || 0,
    cid,
    pages,
  }
}
