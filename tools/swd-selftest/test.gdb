set pagination off
set confirm off
target extended-remote :3333
monitor reset halt
load
monitor reset halt
break toggle
continue
printf "HIT1 loop_counter=%u led_on=%u\n", loop_counter, led_on
next
next
printf "AFTER-NEXT led_on=%u pc=%p\n", led_on, $pc
continue
printf "HIT2 loop_counter=%u\n", loop_counter
set var loop_counter = 1000
continue
printf "HIT3 loop_counter=%u (expected 1001)\n", loop_counter
info breakpoints
delete
bt
monitor reset run
detach
quit
