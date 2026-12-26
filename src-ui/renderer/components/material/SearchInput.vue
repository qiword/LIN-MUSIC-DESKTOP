<template>
  <div :class="$style.container">
    <div :class="[$style.search, {[$style.active]: text}, {[$style.big]: big}, {[$style.small]: small}]">
      <div :class="$style.form">
        <div
          v-if="sourceList.length"
          :class="[$style.picker, { [$style.pickerOpen]: sourceOpen }]"
          data-source-picker
          @click="handleToggleSource"
        >
          <svg :class="$style.pickerIcon" version="1.1" xmlns="http://www.w3.org/2000/svg" xlink="http://www.w3.org/1999/xlink" viewBox="0 0 30.239 30.239" preserveAspectRatio="xMidYMid meet">
            <use xlink:href="#icon-search" />
          </svg>
          <span :class="$style.pickerLabel">{{ currentSourceLabel }}</span>
          <svg
            v-if="text"
            :class="$style.pickerX"
            version="1.1"
            xmlns="http://www.w3.org/2000/svg"
            xlink="http://www.w3.org/1999/xlink"
            viewBox="0 0 24 24"
            preserveAspectRatio="xMidYMid meet"
            @click.stop="handleClearList"
          >
            <use xlink:href="#icon-window-close" />
          </svg>
          <svg
            v-else
            :class="[$style.caret, { [$style.open]: sourceOpen }]"
            version="1.1"
            xmlns="http://www.w3.org/2000/svg"
            xlink="http://www.w3.org/1999/xlink"
            viewBox="0 0 451.847 451.847"
            preserveAspectRatio="xMidYMid meet"
          >
            <use xlink:href="#icon-down" />
          </svg>
        </div>
        <input
          ref="dom_input"
          v-model.trim="text"
          :placeholder="placeholder"
          @focus="handleFocus"
          @blur="handleBlur"
          @input="$emit('update:modelValue', text)"
          @change="sendEvent('change')"
          @keyup.enter="handleSearch"
          @keydown.arrow-down.arrow-up.prevent
          @keyup.arrow-down.prevent="handleKeyDown"
          @keyup.arrow-up.prevent="handleKeyUp"
          @contextmenu="handleContextMenu"
        >
        <button v-if="text" type="button" :class="$style.goBtn" @click="handleSearch">
          <svg viewBox="0 0 24 24" preserveAspectRatio="xMidYMid meet">
            <path d="M6 12h11M12.5 6.5 18 12l-5.5 5.5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" />
          </svg>
        </button>
      </div>
      <div v-if="sourceList.length && sourceOpen" :class="$style.sourceWrap" data-source-wrap>
        <ul :class="$style.sourceList">
          <li
            v-for="item in sourceList"
            :key="item.id"
            :class="[$style.sourceItem, { [$style.sourceActive]: item.id == source }]"
            @click="handleSelectSource(item.id)"
          >
            <span>{{ item.label }}</span>
          </li>
        </ul>
      </div>
      <div v-if="list" :class="$style.list" :style="listStyle">
        <ul ref="dom_list" @mouseleave="selectIndex = -1">
          <li
            v-for="(item, index) in list"
            :key="item"
            :class="{[$style.select]: selectIndex === index }"
            @mouseenter="selectIndex = index"
            @click="handleTemplistClick(index)"
          >
            <span>{{ item }}</span>
          </li>
        </ul>
      </div>
    </div>
  </div>
</template>

<script>
import { clipboardReadText } from '@common/utils/electron'
import { HOTKEY_COMMON } from '@common/hotKey'
import { appSetting } from '@renderer/store/setting'

export default {
  props: {
    placeholder: {
      type: String,
      default: 'Search for something...',
    },
    list: {
      type: Array,
      default() {
        return []
      },
    },
    visibleList: {
      type: Boolean,
      default: false,
    },
    modelValue: {
      type: String,
      default: '',
    },
    big: {
      type: Boolean,
      default: false,
    },
    small: {
      type: Boolean,
      default: false,
    },
    // 搜索源列表（[{ id, label }]），非空时搜索按钮右侧带下拉箭头
    sourceList: {
      type: Array,
      default() {
        return []
      },
    },
    source: {
      type: String,
      default: '',
    },
  },
  emits: ['update:modelValue', 'event', 'source-change'],
  data() {
    return {
      isShow: false,
      text: '',
      selectIndex: -1,
      focus: false,
      sourceOpen: false,
      listStyle: {
        height: 0,
      },
    }
  },
  computed: {
    currentSourceLabel() {
      const item = this.sourceList.find(item => item.id == this.source)
      return item ? item.label : ''
    },
  },
  watch: {
    list(n) {
      if (!this.visibleList) return
      if (this.selectIndex > -1) this.selectIndex = -1
      this.$nextTick(() => {
        this.listStyle.height = this.$refs.dom_list.scrollHeight + 'px'
      })
    },
    modelValue(n) {
      this.text = n
    },
    visibleList(n) {
      n ? this.showList() : this.hideList()
    },
  },
  mounted() {
    if (appSetting['search.isFocusSearchBox']) this.handleFocusInput()
    this.handleRegisterEvent('on')
    this._onDocClick = (e) => {
      if (!this.sourceOpen) return
      const wrap = this.$el.querySelector('[data-source-wrap]')
      if (wrap?.contains(e.target)) return
      // 点击源芯片本身由按钮自己的 click 处理，不能在这里关掉（否则 toggle 失效）。
      let node = e.target
      while (node && node !== this.$el) {
        if (node.getAttribute && node.getAttribute('data-source-picker') !== null) return
        node = node.parentNode
      }
      this.sourceOpen = false
    }
    document.addEventListener('click', this._onDocClick)
  },
  beforeUnmount() {
    this.handleRegisterEvent('off')
    if (this._onDocClick) document.removeEventListener('click', this._onDocClick)
  },
  methods: {
    handleRegisterEvent(action) {
      let eventHub = window.key_event
      let name = action == 'on' ? 'on' : 'off'
      // eslint-disable-next-line @typescript-eslint/unbound-method
      eventHub[name](HOTKEY_COMMON.focusSearchInput.action, this.handleFocusInput)
    },
    handleFocusInput() {
      this.$refs.dom_input.focus()
    },
    handleTemplistClick(index) {
      console.log(index)
      this.sendEvent('listClick', index)
    },
    handleFocus() {
      this.focus = true
      this.sendEvent('focus')
    },
    handleBlur() {
      setTimeout(() => {
        this.focus = false
        this.sendEvent('blur')
      }, 80)
    },
    handleSearch() {
      this.hideList()
      if (this.selectIndex < 0) {
        this.sendEvent('submit')
        return
      }
      this.sendEvent('listClick', this.selectIndex)
    },
    showList() {
      this.isShow = true
      this.listStyle.height = this.$refs.dom_list.scrollHeight + 'px'
    },
    hideList() {
      this.isShow = false
      this.listStyle.height = 0
      this.$nextTick(() => {
        this.selectIndex = -1
      })
    },
    sendEvent(action, data) {
      this.$emit('event', {
        action,
        data,
      })
    },
    handleKeyDown() {
      if (this.list.length) {
        this.selectIndex = this.selectIndex + 1 < this.list.length ? this.selectIndex + 1 : 0
      } else if (this.selectIndex > -1) {
        this.selectIndex = -1
      }
    },
    handleKeyUp() {
      if (this.list.length) {
        this.selectIndex = this.selectIndex - 1 < -1 ? this.list.length - 1 : this.selectIndex - 1
      } else if (this.selectIndex > -1) {
        this.selectIndex = -1
      }
    },
    handleContextMenu() {
      let str = clipboardReadText()
      str = str.trim()
      str = str.replace(/\t|\r\n|\n|\r/g, ' ')
      str = str.replace(/\s+/g, ' ')
      let dom_input = this.$refs.dom_input
      this.text = this.text.substring(0, dom_input.selectionStart) + str + this.text.substring(dom_input.selectionEnd, this.text.length)
      this.$emit('update:modelValue', this.text)
    },
    handleClearList() {
      this.text = ''
      this.$emit('update:modelValue', this.text)
      this.sendEvent('submit')
    },
    handleToggleSource() {
      this.sourceOpen = !this.sourceOpen
      if (this.sourceOpen) this.hideList()
    },
    handleSelectSource(id) {
      this.sourceOpen = false
      if (id == this.source) return
      this.$emit('source-change', id)
    },
  },
}
</script>


<style lang="less" module>
@import '@renderer/assets/styles/layout.less';

.container {
  position: relative;
  width: 300px;
  max-width: 100%;
  height: 34px;
  margin-left: 10px;
  -webkit-app-region: no-drag;
}

// Firefox 地址栏风格：白底胶囊 + 蓝描边（focus）+ 左侧源芯片 + 右端箭头
.search {
  position: absolute;
  width: 100%;
  border-radius: 18px;
  border-width: 1.5px;
  border-style: solid;
  border-color: var(--color-searchbox-border);
  box-sizing: border-box;
  transition: border-color .2s ease, box-shadow .2s ease, background-color @transition-normal;
  display: flex;
  flex-flow: column nowrap;
  background-color: var(--color-searchbox-dropdown-background);

  &.active {
    border-color: var(--color-searchbox-border-focus);
    box-shadow: 0 0 0 2px var(--color-searchbox-border-focus-ring);
  }
  .form {
    display: flex;
    height: 31px;
    position: relative;
    align-items: center;
    input {
      flex: auto;
      border-radius: 18px;
      background-color: transparent;
      border: none;
      min-width: 0;
      outline: none;
      padding: 0 4px 0 10px;
      overflow: hidden;
      font-size: 14px;
      color: var(--color-searchbox-text);
      line-height: 31px;
      &::placeholder {
        color: var(--color-searchbox-placeholder);
        font-size: 14px;
      }
    }
  }
  .picker {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 25px;
    padding: 0 6px 0 8px;
    margin-left: 3px;
    border-radius: 13px;
    background-color: var(--color-searchbox-chip-background);
    color: var(--color-searchbox-text);
    cursor: pointer;
    user-select: none;
    transition: background-color .15s ease;
    &:hover {
      background-color: var(--color-searchbox-chip-hover);
    }
  }
  .pickerOpen {
    background-color: var(--color-searchbox-chip-hover);
  }
  .pickerIcon {
    flex: none;
    width: 13px;
    height: 13px;
    color: var(--color-searchbox-icon);
  }
  .pickerLabel {
    flex: none;
    max-width: 60px;
    font-size: 13px;
    line-height: 25px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .pickerX {
    flex: none;
    width: 12px;
    height: 12px;
    color: var(--color-searchbox-icon);
    padding: 1px;
    box-sizing: content-box;
    border-radius: 50%;
    &:hover {
      color: var(--color-searchbox-icon-hover);
      background-color: var(--color-searchbox-chip-x-hover);
    }
  }
  .caret {
    flex: none;
    width: 9px;
    height: 9px;
    color: var(--color-searchbox-icon);
    transform: rotate(0deg);
    transition: transform .2s ease;
    &.open {
      transform: rotate(180deg);
    }
  }
  .goBtn {
    flex: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 30px;
    height: 100%;
    padding: 0;
    margin-right: 3px;
    border: none;
    border-radius: 50%;
    background-color: transparent;
    color: var(--color-searchbox-arrow);
    cursor: pointer;
    outline: none;
    transition: background-color .15s ease, color .15s ease;
    svg {
      width: 17px;
      height: 17px;
    }
    &:hover {
      background-color: var(--color-searchbox-chip-background);
    }
    &:active {
      background-color: var(--color-searchbox-chip-hover);
    }
  }
  .sourceWrap {
    position: absolute;
    top: 38px;
    left: 0;
    width: 100%;
    z-index: 10;
    background-color: var(--color-searchbox-dropdown-background);
    border-radius: 8px;
    box-shadow: 0 2px 10px rgba(0,0,0,.12);
    overflow: hidden;
    -webkit-app-region: no-drag;
  }
  .sourceList {
    font-size: 13px;
    padding: 4px 0;
  }
  .sourceItem {
    cursor: pointer;
    padding: 8px 14px;
    color: var(--color-searchbox-dropdown-text);
    line-height: 1.3;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    transition: background-color .15s ease;
    &:hover {
      background-color: var(--color-searchbox-dropdown-hover);
    }
  }
  .sourceActive {
    color: var(--color-primary);
    font-weight: 600;
  }
  .list {
    font-size: 13px;
    transition: .3s ease;
    height: 0;
    transition-property: height;
    overflow: hidden;
    border-radius: 0 0 8px 8px;
    li {
      cursor: pointer;
      padding: 8px 10px;
      transition: background-color .2s ease;
      line-height: 1.3;
      span {
        .mixin-ellipsis-2();
      }

      &.select {
        background-color: var(--color-primary-dark-100-alpha-700);
      }
      &:last-child {
        border-bottom-left-radius: 8px;
        border-bottom-right-radius: 8px;
      }
    }
  }
}

.big {
  width: 100%;
  .form {
    height: 27px;
    input {
      line-height: 27px;
    }
  }
}

@media (max-height: 480px) {
  .container {
    height: 28px;
    margin-left: 4px;
  }
  .search .form {
    height: 25px;
    input {
      line-height: 25px;
      font-size: 13px;
      padding: 0 4px 0 8px;
    }
  }
  .search .picker {
    height: 21px;
    padding: 0 5px 0 6px;
  }
  .search .pickerLabel {
    line-height: 21px;
    font-size: 12px;
    max-width: 48px;
  }
  .search .sourceWrap {
    top: 30px;
  }
}


</style>
