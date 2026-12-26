<template>
  <nav :class="$style.menu">
    <ul v-for="group in groups" :key="group.key" :class="$style.group" role="toolbar">
      <li :class="$style.groupTitle" role="presentation">{{ group.title }}</li>
      <li v-for="item in group.items" :key="item.key" :class="$style.navItem" role="presentation">
        <router-link
          :class="[$style.link, { [$style.active]: isActive(item) }]"
          role="tab"
          :aria-selected="isActive(item)"
          :to="item.to"
          :aria-label="item.tips"
          :title="item.tips"
        >
          <span :class="$style.icon">
            <svg version="1.1" xmlns="http://www.w3.org/2000/svg" xlink="http://www.w3.org/1999/xlink" :viewBox="item.iconSize" height="18" width="18" space="preserve">
              <use :xlink:href="item.icon" />
            </svg>
          </span>
          <span :class="$style.text">{{ item.tips }}</span>
        </router-link>
      </li>
    </ul>

    <div :class="$style.footer">
      <router-link
        :class="[$style.link, { [$style.active]: isActive(settingItem) }]"
        role="tab"
        :aria-selected="isActive(settingItem)"
        :to="settingItem.to"
        :aria-label="settingItem.tips"
        :title="settingItem.tips"
      >
        <span :class="$style.icon">
          <svg version="1.1" xmlns="http://www.w3.org/2000/svg" xlink="http://www.w3.org/1999/xlink" :viewBox="settingItem.iconSize" height="18" width="18" space="preserve">
            <use :xlink:href="settingItem.icon" />
          </svg>
        </span>
        <span :class="$style.text">{{ settingItem.tips }}</span>
      </router-link>
    </div>
  </nav>
</template>

<script lang="ts">
import { appSetting } from '@renderer/store/setting'
import { useI18n } from '@root/lang'
import { computed } from '@common/utils/vueTools'
import { useRoute } from '@common/utils/vueRouter'

export default {
  name: 'NavBar',
  setup() {
    const t = useI18n()
    const route = useRoute()

    const groups = computed(() => {
      const downloadItem = {
        key: 'download',
        to: '/download',
        tips: t('download'),
        icon: '#icon-download-2',
        iconSize: '0 0 425.2 425.2',
        name: 'Download',
        enable: appSetting['download.enable'],
      }
      return [
        {
          key: 'online',
          title: t('online_music'),
          items: [
            {
              key: 'search',
              to: '/search',
              tips: t('search'),
              icon: '#icon-search-2',
              iconSize: '0 0 425.2 425.2',
              name: 'Search',
            },
            {
              key: 'songList',
              to: '/songList/list',
              tips: t('song_list'),
              icon: '#icon-album',
              iconSize: '0 0 425.2 425.2',
              name: 'SongList',
            },
            {
              key: 'leaderboard',
              to: '/leaderboard',
              tips: t('leaderboard'),
              icon: '#icon-leaderboard',
              iconSize: '0 0 425.22 425.2',
              name: 'Leaderboard',
            },
          ],
        },
        {
          key: 'video',
          title: t('online_video'),
          items: [
            {
              key: 'video',
              to: '/video',
              tips: t('video'),
              icon: '#icon-video',
              iconSize: '0 0 24 24',
              name: 'Video',
            },
          ],
        },
        {
          key: 'mine',
          title: t('my_music'),
          items: [
            {
              key: 'list',
              to: '/list',
              tips: t('my_list'),
              icon: '#icon-love',
              iconSize: '0 0 444.87 391.18',
              name: 'List',
            },
            ...(downloadItem.enable ? [downloadItem] : []),
          ],
        },
      ]
    })

    // 「我创建的歌单」分组移除后，列表页（/list，含自动补齐的 ?id=）
    // 统一由「我的列表」高亮，不再用子条目排除逻辑（否则点击后不高亮、要点两次）。
    const isActive = (item: { name: string }) => {
      return route.meta.name === item.name
    }

    const settingItem = computed(() => ({
      key: 'setting',
      to: '/setting',
      tips: t('setting'),
      icon: '#icon-setting',
      iconSize: '0 0 493.23 436.47',
      name: 'Setting',
    }))

    return {
      appSetting,
      groups,
      isActive,
      settingItem,
    }
  },
}
</script>

<style lang="less" module>
@import '@renderer/assets/styles/layout.less';

.menu {
  flex: 1 1 0;
  min-height: 0;
  display: flex;
  flex-flow: column nowrap;
  overflow-y: auto;
  overflow-x: hidden;
  padding: 24px 0 8px 0;
  -webkit-app-region: no-drag;
}

.group {
  list-style: none;
  margin: 0 0 22px 0;
  padding: 0;
}

.groupTitle {
  font-size: 13px;
  color: var(--color-aside-title);
  padding: 0 16px 12px 16px;
  .mixin-ellipsis-1();
}

.navItem {
  display: block;
}

.link {
  box-sizing: border-box;
  height: 44px;
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 0 16px;
  margin: 0 12px 2px 12px;
  border-radius: 8px;
  color: var(--color-aside-text);
  font-size: 15px;
  cursor: pointer;
  text-decoration: none;
  outline: none;
  transition: @transition-fast;
  transition-property: background-color, color;

  .mixin-ellipsis-1();

  &:hover {
    background-color: var(--color-aside-hover);
  }

  &.active {
    background-color: var(--color-aside-active);
    color: #fff;

    &:hover {
      background-color: var(--color-aside-active-hover);
    }
  }
}

.subLink {
  margin-left: 16px;
  font-size: 14px;
  color: var(--color-aside-sub-text);
}

.icon {
  flex: none;
  width: 20px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
}

.text {
  flex: 1 1 0;
  min-width: 0;
  // 自渲染文字基线比浏览器偏低约 2.5px：用 padding-bottom 把行盒上移，
  // 让字形与图标在 44/32px 导航项内视觉居中
  padding-bottom: 5px;
  .mixin-ellipsis-1();
}

.footer {
  margin-top: auto;
  padding-top: 8px;
}

// 矮窗口（如 640×400 默认窗口）：压缩纵向节奏，让全部导航项直接可见、不出现滚动裁切
@media (max-height: 480px) {
  .menu {
    padding: 6px 0 4px 0;
  }
  .group {
    margin: 0 0 4px 0;
  }
  .groupTitle {
    font-size: 12px;
    padding: 0 20px 4px 20px;
  }
  .link {
    height: 32px;
    padding: 0 20px;
    margin: 0 8px 0 8px;
    font-size: 14px;
  }
  .subLink {
    margin-left: 20px;
    font-size: 13px;
  }
  .footer {
    padding-top: 4px;
  }
}
</style>
