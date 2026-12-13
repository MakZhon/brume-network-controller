<svg viewBox="0 0 360 245" fill="none" aria-hidden="true">
  <defs>
    <linearGradient id="top" x1="0" x2=".8" y1=".1" y2="1">
      <stop stop-color="#647086" /><stop offset=".46" stop-color="#424c62" /><stop offset="1" stop-color="#283044" />
    </linearGradient>
    <linearGradient id="face">
      <stop stop-color="#2c3449" /><stop offset=".15" stop-color="#414b60" /><stop offset=".84" stop-color="#343c52" />
      <stop offset=".95" stop-color="#262e43" /><stop offset="1" stop-color="#151a29" />
    </linearGradient>
    <linearGradient id="edge" x1="0" x2="0" y1="0" y2="1">
      <stop stop-color="#242b40" /><stop offset="1" stop-color="#101525" />
    </linearGradient>
    <pattern id="vents" width="6" height="31" patternUnits="userSpaceOnUse">
      <rect width="3.2" height="30" rx="1.5" fill="#060a16" />
      <path d="M4 1V29" stroke="#424c5e" />
    </pattern>
    <pattern id="channels" width="5.5" height="90" patternUnits="userSpaceOnUse">
      <rect width="3.2" height="90" rx="1.6" fill="#232c40"/>
      <path d="M3.5 0v90" stroke="#8491a8" stroke-opacity=".65"/>
    </pattern>
    <filter id="shadow" x="-60%" width="220%" y="-80%" height="260%">
      <feGaussianBlur stdDeviation="10" />
    </filter>
    <filter id="glow" x="-100%" width="300%" y="-200%" height="500%">
      <feGaussianBlur stdDeviation="3" />
    </filter>
  </defs>
  <!-- The tracks are decorative; they don't represent observed connections. -->
  <g stroke="#c6bcff" stroke-width="1.2">
    <path d="m93 160-49 34H18m101-25-50 37H38l-60 45m157-72-87 67m118-52-52 40v20M78 144l-34 25H27M233 182l35 11 25-18 83 21M220 189l57 17 20-16 46 12M193 193l86 27 23-17 71 19M260 156l104 25m-92-37 104 25M83 94 44 83v-9L5 63M104 79 60 66V56L27 47m105 20L87 53V36L50 26M251 55l24-17h28l33-24M268 66l22-16h23l47-33M290 77l21-15h14l45-32M313 90l24-17h33"/>
    {#each [[18,194],[27,169],[343,202],[336,14],[27,47],[50,26],[69,206],[279,220],[302,203],[275,38]] as point}
      <circle cx={point[0]} cy={point[1]} r="3.1" fill="#f3f1ff" />
    {/each}
  </g>
  <path d="m43 157 91-75 181 43-107 93z" fill="#534596" opacity=".34" filter="url(#shadow)" />
  <path d="m57 157 91-75 154 42-96 82z" fill="#171634" opacity=".55" filter="url(#shadow)" />
  <path d="M51 144v13q0 7 8 9l140 40q9 3 16-2l90-70q6-5 5-15z" fill="#121629"/>
  <path d="M44 106v42q0 10 10 12l144 42q10 3 17-2l9-10-2-45z" fill="url(#face)"/>
  <path d="M212 151v50l95-73q7-5 7-13V72z" fill="url(#edge)" />
  <g transform="matrix(1 -.77 0 1 221 155)">
    <rect width="84" height="31" fill="url(#vents)"/>
  </g>
  <path d="M44 106v5q1 7 10 10l144 42q12 4 22-4l88-70q6-4 6-10v-6z" fill="#141b2d" />
  <path d="M44 105v3q1 6 10 9l144 42q12 4 22-4l88-70q6-4 6-10v-4z" fill="#566179" />
  <path d="M49 99 141 31q7-6 19-3l145 38q16 4 4 14l-91 72q-8 7-21 3L53 114q-16-5-4-15Z" fill="url(#top)" stroke="#6b778e" stroke-width="1.4"/>
  <g transform="matrix(1 .28 -1 .76 148 34)">
    <rect x="3" width="28" height="90" rx="3" fill="url(#channels)" />
    <rect x="124" width="28" height="90" rx="3" fill="url(#channels)" />
    <text x="77" y="52" text-anchor="middle" fill="#c1ccdc" font-family="Arial,sans-serif" font-weight="700" font-size="18">GL.iNet</text>
  </g>
  <g transform="matrix(1 .29 0 1 65 134)">
    <rect width="52" height="9" rx="4" fill="#171e2e"/>
    {#each [7,20,33,46] as x}
      <circle cx={x} cy="4.5" r="3" fill="#4ef6df" filter="url(#glow)"/>
      <circle cx={x} cy="4.5" r="1.75" fill="#89ffe5"/>
    {/each}
    <rect x="107" y="1" width="23" height="7" rx="3.5" fill="#171c2d"/>
    <rect x="108" y="1" width="13" height="6" rx="3" fill="#636e81"/>
  </g>
</svg>
