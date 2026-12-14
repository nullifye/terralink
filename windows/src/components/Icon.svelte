<!-- Fluent System Icons (MIT, @fluentui/svg-icons): the icon set Windows 11 uses. -->
<script lang="ts" module>
  import send from '@fluentui/svg-icons/icons/send_20_filled.svg?raw'
  import search from '@fluentui/svg-icons/icons/search_20_regular.svg?raw'
  import call from '@fluentui/svg-icons/icons/call_20_filled.svg?raw'
  import callRegular from '@fluentui/svg-icons/icons/call_20_regular.svg?raw'
  import callEnd from '@fluentui/svg-icons/icons/call_end_20_filled.svg?raw'
  import warning from '@fluentui/svg-icons/icons/warning_20_filled.svg?raw'
  import location from '@fluentui/svg-icons/icons/location_20_filled.svg?raw'
  import map from '@fluentui/svg-icons/icons/map_20_regular.svg?raw'
  import mic from '@fluentui/svg-icons/icons/mic_20_filled.svg?raw'
  import micOff from '@fluentui/svg-icons/icons/mic_off_20_filled.svg?raw'
  import shieldCheck from '@fluentui/svg-icons/icons/shield_checkmark_20_filled.svg?raw'
  import shield from '@fluentui/svg-icons/icons/shield_20_regular.svg?raw'
  import add from '@fluentui/svg-icons/icons/add_circle_20_regular.svg?raw'
  import settings from '@fluentui/svg-icons/icons/settings_20_regular.svg?raw'
  import dismiss from '@fluentui/svg-icons/icons/dismiss_20_regular.svg?raw'
  import copy from '@fluentui/svg-icons/icons/copy_20_regular.svg?raw'
  import chat from '@fluentui/svg-icons/icons/chat_20_filled.svg?raw'
  import person from '@fluentui/svg-icons/icons/person_20_filled.svg?raw'
  import clock from '@fluentui/svg-icons/icons/clock_20_regular.svg?raw'
  import error from '@fluentui/svg-icons/icons/error_circle_20_filled.svg?raw'
  import retry from '@fluentui/svg-icons/icons/arrow_clockwise_20_regular.svg?raw'
  import edit from '@fluentui/svg-icons/icons/edit_20_regular.svg?raw'
  import block from '@fluentui/svg-icons/icons/hand_right_20_filled.svg?raw'
  import muted from '@fluentui/svg-icons/icons/speaker_mute_20_filled.svg?raw'
  import moon from '@fluentui/svg-icons/icons/weather_moon_20_filled.svg?raw'
  import walkie from '@fluentui/svg-icons/icons/walkie_talkie_20_regular.svg?raw'
  import wifi from '@fluentui/svg-icons/icons/wifi_1_20_regular.svg?raw'
  import bluetooth from '@fluentui/svg-icons/icons/bluetooth_20_regular.svg?raw'
  import mesh from '@fluentui/svg-icons/icons/organization_20_regular.svg?raw'
  import info from '@fluentui/svg-icons/icons/info_20_regular.svg?raw'
  import history from '@fluentui/svg-icons/icons/history_20_regular.svg?raw'
  import inbox from '@fluentui/svg-icons/icons/mail_inbox_arrow_down_20_regular.svg?raw'
  import live from '@fluentui/svg-icons/icons/live_20_regular.svg?raw'
  import check from '@fluentui/svg-icons/icons/checkmark_circle_20_filled.svg?raw'
  import vibrate from '@fluentui/svg-icons/icons/phone_vibrate_20_filled.svg?raw'
  import batteryCharge from '@fluentui/svg-icons/icons/battery_charge_20_regular.svg?raw'
  import antenna from '@fluentui/svg-icons/icons/cellular_data_1_20_regular.svg?raw'
  import radar from '@fluentui/svg-icons/icons/radar_20_regular.svg?raw'
  import battery0 from '@fluentui/svg-icons/icons/battery_0_20_regular.svg?raw'
  import battery3 from '@fluentui/svg-icons/icons/battery_3_20_regular.svg?raw'
  import battery5 from '@fluentui/svg-icons/icons/battery_5_20_regular.svg?raw'
  import battery8 from '@fluentui/svg-icons/icons/battery_8_20_regular.svg?raw'
  import battery10 from '@fluentui/svg-icons/icons/battery_10_20_regular.svg?raw'
  import people from '@fluentui/svg-icons/icons/people_team_20_filled.svg?raw'
  import peopleAdd from '@fluentui/svg-icons/icons/people_add_20_regular.svg?raw'
  import personAdd from '@fluentui/svg-icons/icons/person_add_20_regular.svg?raw'
  import personDelete from '@fluentui/svg-icons/icons/person_delete_20_regular.svg?raw'
  import leave from '@fluentui/svg-icons/icons/arrow_exit_20_regular.svg?raw'
  import play from '@fluentui/svg-icons/icons/play_20_filled.svg?raw'
  import pause from '@fluentui/svg-icons/icons/pause_20_filled.svg?raw'
  import trash from '@fluentui/svg-icons/icons/delete_20_regular.svg?raw'
  import more from '@fluentui/svg-icons/icons/more_horizontal_20_regular.svg?raw'
  import mailbox from '@fluentui/svg-icons/icons/mail_inbox_20_regular.svg?raw'
  const icons = { send, search, call, callRegular, callEnd, warning, location, map, mic, micOff, shieldCheck, shield, add, settings, dismiss, copy, chat, person, clock, error, retry, edit, block, muted, moon, walkie, wifi, bluetooth, mesh, info, history, inbox, live, check, vibrate, batteryCharge, antenna, radar, battery0, battery3, battery5, battery8, battery10, people, peopleAdd, personAdd, personDelete, leave, play, pause, trash, more, mailbox }
  export type IconName = keyof typeof icons
</script>

<script lang="ts">
  let { name, size = 16, label = undefined }: { name: IconName; size?: number; label?: string } = $props()
</script>

<span class="icon" style="width:{size}px;height:{size}px" role={label ? 'img' : undefined} aria-label={label} aria-hidden={label ? undefined : 'true'}>
  {@html icons[name]}
</span>
