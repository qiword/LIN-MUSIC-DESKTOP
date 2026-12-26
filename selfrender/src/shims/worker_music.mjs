// worker.main 中需要音频元数据/编码检测的方法：由 Rust 临时起 Node 子进程执行。
//
// 对应前端：
//   - src/renderer/worker/main/music.ts 的 getMusicFilePic / getMusicFileLyric
//   - src/renderer/worker/main/list.ts  的 createLocalMusicInfos
//   - src/renderer/utils/music.ts 的 getLocalMusicFilePic / getLocalMusicFileLyric /
//     createLocalMusicInfo
//
// 这些依赖 `music-metadata`（ESM）、`iconv-lite`、`jschardet` 和 krc 解码，
// 在 QuickJS 渲染层里跑不动；这里用本仓库 `node_modules` 的依赖原样执行，
// 输出 JSON 给宿主。
//
// 协议：stdin 读入一个 JSON `{ method, args }`，stdout 输出一个 JSON 结果
// （成功为方法返回值，失败为 `{"__error": "..."}`）。
import { createRequire } from 'node:module'
import { fileURLToPath } from 'node:url'
import path from 'node:path'
import fs from 'node:fs'
import zlib from 'node:zlib'

const require = createRequire(import.meta.url)
const projectRoot = path.resolve(fileURLToPath(new URL('.', import.meta.url)), '..', '..')
// 让 music-metadata 等从 LIN-MUSIC-DESKTOP 的 node_modules 解析。
process.chdir(projectRoot)

const readStdin = async() => {
  const chunks = []
  for await (const chunk of process.stdin) chunks.push(chunk)
  return Buffer.concat(chunks).toString('utf8')
}

// --- 复刻 src/renderer/utils/music.ts ---
const checkPath = async(p) => {
  try {
    await fs.promises.access(p, fs.constants.F_OK)
    return true
  } catch {
    return false
  }
}

const formatPlayTime = (time) => {
  const m = Math.trunc(time / 60)
  const s = Math.trunc(time % 60)
  const numFix = (n) => (n < 10 ? `0${n}` : `${n}`)
  return m === 0 && s === 0 ? '--/--' : `${numFix(m)}:${numFix(s)}`
}

const extname = (p) => path.extname(p)
const basename = (p, ext) => path.basename(p, ext)

const formatSinger = (singers) => {
  return singers.map(a => a.trim()).join('、')
}

const createLocalMusicInfo = async(p) => {
  if (!(await checkPath(p))) return null
  const { parseFile } = await import('music-metadata/node')
  let metadata
  try {
    metadata = await parseFile(p)
  } catch (err) {
    return null
  }
  const ext = extname(p)
  const name = (metadata.common.title || basename(p, ext)).trim()
  const singer = metadata.common.artists?.length ? formatSinger(metadata.common.artists) : ''
  const interval = metadata.format.duration ? formatPlayTime(metadata.format.duration) : ''
  const albumName = metadata.common.album?.trim() ?? ''
  return {
    id: p,
    name,
    singer,
    source: 'local',
    interval,
    meta: {
      albumName,
      filePath: p,
      songId: p,
      picUrl: '',
      ext: ext.replace(/^\./, ''),
    },
  }
}

// --- 本地歌词/封面（复刻 getLocalMusicFilePic / getLocalMusicFileLyric）---
let prevFileInfo = { path: '', promise: Promise.resolve(null) }
const getFileMetadata = async(p) => {
  if (prevFileInfo.path === p) return prevFileInfo.promise
  prevFileInfo.path = p
  prevFileInfo.promise = checkPath(p).then(async(isExist) => {
    if (!isExist) return null
    const { parseFile } = await import('music-metadata/node')
    return parseFile(p).catch(() => null)
  })
  return prevFileInfo.promise
}

const getLocalMusicFilePic = async(p) => {
  const filePath = new RegExp('\\' + extname(p) + '$')
  let picPath = p.replace(filePath, '.jpg')
  let stats = await fs.promises.stat(picPath).catch(() => null)
  if (stats) return picPath
  picPath = p.replace(filePath, '.png')
  stats = await fs.promises.stat(picPath).catch(() => null)
  if (stats) return picPath
  const metadata = await getFileMetadata(p)
  if (!metadata) return null
  const { selectCover } = await import('music-metadata/node')
  const cover = selectCover(metadata.common.picture)
  if (!cover) return null
  return { format: cover.format, data: cover.data }
}

const getLocalMusicFileLyric = async(p) => {
  const filePath = new RegExp('\\' + extname(p) + '$')
  let lrcPath = p.replace(filePath, '.lrc')
  let stats = await fs.promises.stat(lrcPath).catch(() => null)
  if (stats && stats.size < 1024 * 1024 * 10) {
    const lrcBuf = await fs.promises.readFile(lrcPath)
    const { detect } = await import('jschardet')
    const { confidence, encoding } = detect(lrcBuf)
    if (encoding && confidence > 0.8) {
      const iconv = (await import('iconv-lite')).default
      if (iconv.encodingExists(encoding)) {
        const lrc = iconv.decode(lrcBuf, encoding)
        if (lrc) return { lyric: lrc }
      }
    }
  }
  // krc：先尝试，失败忽略；解码逻辑与 @common/utils/lyricUtils/kg 一致。
  lrcPath = p.replace(filePath, '.krc')
  stats = await fs.promises.stat(lrcPath).catch(() => null)
  if (stats && stats.size < 1024 * 1024 * 10) {
    try {
      const lrcBuf = await fs.promises.readFile(lrcPath)
      const decoded = decodeKrc(lrcBuf)
      if (decoded) return decoded
    } catch {}
  }
  const metadata = await getFileMetadata(p)
  if (!metadata) return null
  for (const info of Object.values(metadata.native)) {
    for (const ust of info) {
      switch (ust.id) {
        case 'LYRICS': {
          const value = typeof ust.value === 'string' ? ust.value : (ust.value && ust.value.text)
          if (value && value.length > 10) return { lyric: value }
          break
        }
        case 'USLT': {
          const value = ust.value
          if (value && value.text && value.text.length > 10) return { lyric: value.text }
          break
        }
      }
    }
  }
  return null
}

const parseLyric = (lrc) => {
  const verifyAwlrc = (s) => /(?:^|\s*)\[\d+:\d+(?:\.\d+)]<\d+,\d+>.+$/m.test(s)
  const verifylrc = (s) => /(?:^|\s*)\[\d+:\d+(?:\.\d+)].+$/m.test(s)
  const lrcTags = {
    awlrc: { name: 'lxlyric', verify: verifyAwlrc },
    lrc: { name: 'lyric', verify: verifylrc },
    tlrc: { name: 'tlyric', verify: verifylrc },
    rlrc: { name: 'rlyric', verify: verifylrc },
  }
  const tagRxp = /(?:^|\n\s*)\[awlrc:([^\]]+)]/i
  const lrcRxp = /^(lrc|awlrc|tlrc|rlrc):([^,]+)$/i
  const parse = (content) => {
    const lyricInfo = {}
    for (const lrc of content.trim().split(',')) {
      const result = lrcRxp.exec(lrc.trim())
      if (!result) continue
      const target = lrcTags[result[1].toLowerCase()]
      if (!target) continue
      const data = Buffer.from(result[2], 'base64').toString('utf-8').trim()
      if (target.verify(data)) lyricInfo[target.name] = data
    }
    return lyricInfo
  }
  let parsedInfo = {}
  const lyric = lrc.replace(tagRxp, (_, p1) => {
    parsedInfo = parse(p1)
    return ''
  }).trim()
  return { lyric, ...parsedInfo }
}

const getMusicFileLyric = async(filePath) => {
  const lyric = await getLocalMusicFileLyric(filePath)
  if (!lyric) return null
  return (lyric.lxlyric || lyric.tlyric || lyric.rlyric) ? lyric : parseLyric(lyric.lyric)
}

const getMusicFilePic = async(filePath) => {
  const picture = await getLocalMusicFilePic(filePath)
  if (!picture) return ''
  if (typeof picture === 'string') return picture
  return `data:${picture.format};base64,${Buffer.from(picture.data).toString('base64')}`
}

const createLocalMusicInfos = async(filePaths) => {
  const list = []
  for (const p of filePaths) {
    const musicInfo = await createLocalMusicInfo(p)
    if (musicInfo) list.push(musicInfo)
  }
  return list
}

// --- KRC 解码（复刻 @common/utils/lyricUtils/kg + decodeName）---
const decodeName = (str = '') => {
  if (!str) return ''
  return str
    .replace(/&amp;/g, '&')
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
}

const enc_key = Buffer.from([0x40, 0x47, 0x61, 0x77, 0x5e, 0x32, 0x74, 0x47, 0x51, 0x36, 0x31, 0x2d, 0xce, 0xd2, 0x6e, 0x69], 'binary')
const decodeLyric = (str) => {
  if (!str.length) return null
  const buf_str = Buffer.from(str, 'base64').subarray(4)
  for (let i = 0, len = buf_str.length; i < len; i++) {
    buf_str[i] = buf_str[i] ^ enc_key[i % 16]
  }
  const result = zlib.inflateSync(buf_str)
  return result.toString()
}

const headExp = /^.*\[id:\$\w+\]\n/
const parseKrcLyric = (str) => {
  str = str.replace(/\r/g, '')
  if (headExp.test(str)) str = str.replace(headExp, '')
  const trans = str.match(/\[language:([\w=\\/+]+)\]/)
  let lyric, rlyric, tlyric
  if (trans) {
    str = str.replace(/\[language:[\w=\\/+]+\]\n/, '')
    const json = JSON.parse(Buffer.from(trans[1], 'base64').toString())
    for (const item of json.content) {
      switch (item.type) {
        case 0: rlyric = item.lyricContent; break
        case 1: tlyric = item.lyricContent; break
      }
    }
  }
  let i = 0
  let lxlyric = str.replace(/\[((\d+),\d+)\].*/g, str2 => {
    const result = str2.match(/\[((\d+),\d+)\].*/)
    let time = parseInt(result[2])
    const ms = (time % 1000).toString().padStart(3, '0')
    time /= 1000
    const m = parseInt(time / 60).toString().padStart(2, '0')
    time %= 60
    const s = parseInt(time).toString().padStart(2, '0')
    time = `${m}:${s}.${ms}`
    if (rlyric) rlyric[i] = `[${time}]${rlyric[i]?.join('') ?? ''}`
    if (tlyric) tlyric[i] = `[${time}]${tlyric[i]?.join('') ?? ''}`
    i++
    return str2.replace(result[1], time)
  })
  rlyric = rlyric ? rlyric.join('\n') : ''
  tlyric = tlyric ? tlyric.join('\n') : ''
  lxlyric = lxlyric.replace(/<(\d+,\d+),\d+>/g, '<$1>')
  lxlyric = decodeName(lxlyric)
  lyric = lxlyric.replace(/<\d+,\d+>/g, '')
  rlyric = decodeName(rlyric)
  tlyric = decodeName(tlyric)
  return { lyric, tlyric, rlyric, lxlyric }
}

const decodeKrc = (data) => {
  try {
    const text = decodeLyric(data)
    if (text == null) return null
    return parseKrcLyric(text)
  } catch {
    return null
  }
}

const main = async() => {
  const input = JSON.parse(await readStdin())
  const method = input.method
  const args = input.args || []
  try {
    let result
    switch (method) {
      case 'createLocalMusicInfos':
        result = await createLocalMusicInfos(args[0] || [])
        break
      case 'getMusicFilePic':
        result = await getMusicFilePic(args[0])
        break
      case 'getMusicFileLyric':
        result = await getMusicFileLyric(args[0])
        break
      default:
        throw new Error('未知 music 方法：' + method)
    }
    process.stdout.write(JSON.stringify({ ok: true, value: result }))
  } catch (err) {
    process.stdout.write(JSON.stringify({ ok: false, error: String(err && err.message || err) }))
  }
}

main()
