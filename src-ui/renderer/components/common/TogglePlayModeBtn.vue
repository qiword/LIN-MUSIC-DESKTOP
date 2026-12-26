<template>
  <material-popup-btn ref="btn_ref" :class="$style.btnContent">
    <button :class="$style.btn" :aria-label="nextTogglePlayName">
      <svg
        v-if="appSetting['player.togglePlayMethod'] == 'listLoop'"
        version="1.1"
        xmlns="http://www.w3.org/2000/svg"
        xlink="http://www.w3.org/1999/xlink"
        height="80%" viewBox="0 0 24 24" space="preserve"
      >
        <use xlink:href="#icon-list-loop" />
      </svg>
      <svg
        v-else-if="appSetting['player.togglePlayMethod'] == 'random'"
        version="1.1"
        xmlns="http://www.w3.org/2000/svg"
        xlink="http://www.w3.org/1999/xlink"
        width="100%" viewBox="0 0 24 24" space="preserve"
      >
        <use xlink:href="#icon-list-random" />
      </svg>
      <svg
        v-else-if="appSetting['player.togglePlayMethod'] == 'list'"
        version="1.1"
        xmlns="http://www.w3.org/2000/svg"
        xlink="http://www.w3.org/1999/xlink"
        width="100%" viewBox="0 0 32 32" space="preserve"
      >
        <use xlink:href="#icon-list-order" />
      </svg>
      <svg
        v-else-if="appSetting['player.togglePlayMethod'] == 'singleLoop'"
        version="1.1"
        xmlns="http://www.w3.org/2000/svg"
        xlink="http://www.w3.org/1999/xlink"
        width="100%" viewBox="0 0 24 24" space="preserve"
      >
        <use xlink:href="#icon-single-loop" />
      </svg>
      <svg v-else version="1.1" xmlns="http://www.w3.org/2000/svg" xlink="http://www.w3.org/1999/xlink" width="100%" viewBox="0 0 32 32" space="preserve">
        <use xlink:href="#icon-single" />
      </svg>
    </button>
    <template #content>
      <div :class="$style.setting">
        <button :class="$style.modeItem" :aria-label="$t('player__play_mode_random')" @click="toggleMode('random')">
          <svg version="1.1" xmlns="http://www.w3.org/2000/svg" xlink="http://www.w3.org/1999/xlink" viewBox="0 0 24 24" space="preserve">
            <use xlink:href="#icon-list-random" />
          </svg>
          <span>{{ $t('player__play_mode_random') }}</span>
        </button>
        <button :class="$style.modeItem" :aria-label="$t('player__play_mode_list')" @click="toggleMode('list')">
          <svg version="1.1" xmlns="http://www.w3.org/2000/svg" xlink="http://www.w3.org/1999/xlink" viewBox="0 0 32 32" space="preserve">
            <use xlink:href="#icon-list-order" />
          </svg>
          <span>{{ $t('player__play_mode_list') }}</span>
        </button>
        <button :class="$style.modeItem" :aria-label="$t('player__play_mode_single_loop')" @click="toggleMode('singleLoop')">
          <svg version="1.1" xmlns="http://www.w3.org/2000/svg" xlink="http://www.w3.org/1999/xlink" viewBox="0 0 24 24" space="preserve">
            <use xlink:href="#icon-single-loop" />
          </svg>
          <span>{{ $t('player__play_mode_single_loop') }}</span>
        </button>
        <button :class="$style.modeItem" :aria-label="$t('player__play_mode_list_loop')" @click="toggleMode('listLoop')">
          <svg version="1.1" xmlns="http://www.w3.org/2000/svg" xlink="http://www.w3.org/1999/xlink" viewBox="0 0 24 24" space="preserve">
            <use xlink:href="#icon-list-loop" />
          </svg>
          <span>{{ $t('player__play_mode_list_loop') }}</span>
        </button>
        <button :class="$style.modeItem" :aria-label="$t('player__play_mode_off')" @click="toggleMode('none')">
          <svg version="1.1" xmlns="http://www.w3.org/2000/svg" xlink="http://www.w3.org/1999/xlink" viewBox="0 0 32 32" space="preserve">
            <use xlink:href="#icon-single" />
          </svg>
          <span>{{ $t('player__play_mode_off') }}</span>
        </button>
      </div>
    </template>
  </material-popup-btn>
</template>

<script setup>
import { ref } from '@common/utils/vueTools'
// import useNextTogglePlay from '@renderer/utils/compositions/useNextTogglePlay'
// import useToggleDesktopLyric from '@renderer/utils/compositions/useToggleDesktopLyric'
// import { musicInfo, playMusicInfo } from '@renderer/store/player/state'
import { appSetting } from '@renderer/store/setting'
import useNextTogglePlay from '@renderer/utils/compositions/useNextTogglePlay'

const btn_ref = ref(null)

const {
  nextTogglePlayName,
  toggleNextPlayMode,
} = useNextTogglePlay()

const toggleMode = (mode) => {
  btn_ref.value.hide()
  toggleNextPlayMode(mode)
}

</script>

<style lang="less" module>
@import '@renderer/assets/styles/layout.less';
.btnContent {
  flex: none;
  height: 100%;
  // 触发器按钮撑满容器高度，使图标与同排其他按钮在同一垂直中心。
  > .btn {
    height: 100%;
  }
}

.btn {
  position: relative;
  // color: var(--color-button-font);
  justify-content: center;
  align-items: center;
  transition: color @transition-normal;
  cursor: pointer;
  background-color: transparent;
  border: none;
  width: 24px;
  display: flex;
  flex-flow: column nowrap;
  padding: 0;

  svg {
    transition: opacity @transition-fast;
    opacity: 1;
    filter: drop-shadow(0 0 1px rgba(0, 0, 0, 0.2));
  }
  &:hover {
    color: var(--color-primary-dark-100);
    svg {
      opacity: 1;
    }
  }
  &:active {
    color: var(--color-primary-dark-200);
    svg {
      opacity: 1;
    }
  }
}

// 竖向播放模式菜单：图标 + 文字
.setting {
  width: 140px;
  display: flex;
  flex-flow: column nowrap;
  gap: 2px;
  padding: 2px 0;
}

.modeItem {
  width: 100%;
  padding: 10px 10px;
  display: flex;
  flex-flow: row nowrap;
  align-items: center;
  gap: 12px;
  border: none;
  border-radius: 8px;
  background-color: transparent;
  color: var(--color-font);
  font-size: 16px;
  line-height: 22px;
  text-align: left;
  cursor: pointer;
  transition: @transition-fast;
  transition-property: background-color, color;

  svg {
    flex: none;
    width: 22px;
    height: 22px;
    fill: currentColor;
  }

  span {
    flex: 1 1 0;
    min-width: 0;
    .mixin-ellipsis-1();
  }

  &:hover {
    background-color: var(--color-primary-background);
    color: var(--color-primary);
  }
  &:active {
    background-color: var(--color-primary-background-hover);
  }
}

</style>
