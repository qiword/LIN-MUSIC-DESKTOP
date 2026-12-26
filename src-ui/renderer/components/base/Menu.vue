<template>
  <teleport to="#root">
    <ul ref="dom_menu" :class="$style.list" :style="menuStyles" role="toolbar" :aria-hidden="!modelValue">
      <li
        v-for="item in menus"
        v-show="!item.hide && (item.action == 'download' ? appSetting['download.enable'] : true)"
        :key="item.action"
        :class="$style.listItem"
        role="tab"
        tabindex="0"
        :aria-label="item[itemName]"
        ignore-tip
        :disabled="item.disabled ? true : null"
        @click="menuClick(item)"
      >
        {{ item[itemName] }}
      </li>
    </ul>
  </teleport>
</template>

<script>
import { computed } from '@common/utils/vueTools'
import useMenuLocation from '@renderer/utils/compositions/useMenuLocation'

import { appSetting } from '@renderer/store/setting'


export default {
  name: 'MenuToolBar',
  props: {
    modelValue: {
      type: Boolean,
      required: true,
    },
    xy: {
      type: Object,
      required: true,
    },
    menus: {
      type: Array,
      default() {
        return []
      },
    },
    itemName: {
      type: String,
      default: 'name',
    },
  },
  emits: ['update:modelValue', 'menu-click'],
  setup(props, { emit }) {
    const visible = computed(() => props.modelValue)
    const location = computed(() => props.xy)

    const onHide = () => {
      emit('update:modelValue', false)
      menuClick(null)
    }

    const { dom_menu, menuStyles } = useMenuLocation({
      visible,
      location,
      onHide,
    })

    const menuClick = (item) => {
      if (item?.disabled) return
      emit('menu-click', item)
    }

    return {
      dom_menu,
      menuStyles,
      menuClick,
      appSetting,
    }
  },
}
</script>


<style lang="less" module>
@import '@renderer/assets/styles/layout.less';

.list {
  font-size: 14px;
  position: absolute;
  opacity: 0;
  transform: scale(0);
  transform-origin: 0 0 0;
  transition: .14s ease;
  transition-property: transform, opacity;
  border-radius: 10px;
  padding: 6px;
  background-color: var(--color-content-background);
  box-shadow: 0 4px 16px rgba(0, 0, 0, .14);
  z-index: 10;
  overflow: hidden;
}

.listItem {
  cursor: pointer;
  min-width: 120px;
  line-height: 20px;
  padding: 8px 12px;
  margin-bottom: 2px;
  text-align: left;
  border-radius: 8px;
  color: var(--color-font);
  outline: none;
  transition: @transition-fast;
  transition-property: background-color, color;
  box-sizing: border-box;
  .mixin-ellipsis-1();

  &:last-child {
    margin-bottom: 0;
  }
  &:hover {
    background-color: var(--color-primary-background);
    color: var(--color-primary);
  }
  &:active {
    background-color: var(--color-primary-background-hover);
    color: var(--color-primary);
  }

  &[disabled] {
    cursor: default;
    opacity: .4;
    color: inherit;
    &:hover {
      background: none !important;
      color: inherit;
    }
  }
}

</style>
