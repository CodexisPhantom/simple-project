import Link from '@docusaurus/Link';
import Layout from '@theme/Layout';

const ways = [
  {to: '/guide/players/', title: 'Play', text: 'Set up the launcher and join a server'},
  {to: '/guide/server-owner-guide/', title: 'Run a server', text: 'On your own computer, with your own rules'},
  {to: '/guide/resource-developer-guide/', title: 'Make resources', text: 'Lua scripts that say what a server does'},
  {to: '/guide/reference/', title: 'Look something up', text: 'Settings, commands, ports, the script API'},
];

export default function Home() {
  return (
    <Layout title="Documentation" description="How to play on SixM, run a server and make resources.">
      <main className="container front">
        <h1>SixM</h1>
        <p className="front-lead">
          SixM is a multiplayer platform where anybody can run a server and decide what happens on it.
        </p>
        <p>
          It is source-available, and free for non-commercial use. It has a launcher for players, a server, and
          scripts in Lua. <Link to="/guide/about/how-it-works/">See how the parts fit together.</Link>
        </p>

        {/* A guide sign, as the launcher has them: a place to go on each line. */}
        <nav className="sign" aria-label="Where to go">
          <ul>
            {ways.map((way) => (
              <li key={way.to}>
                <Link to={way.to}>
                  <strong>{way.title}</strong>
                  <span>{way.text}</span>
                  <span className="sign-arrow" aria-hidden="true">
                    →
                  </span>
                </Link>
              </li>
            ))}
          </ul>
        </nav>

        <div className="front-state">
          <section>
            <h2>What works today</h2>
            <ul>
              <li>The server runs, and bots can join it.</li>
              <li>Resources run on the server, and their tests run both sides.</li>
              <li>The launcher and the central services pass their automatic tests.</li>
            </ul>
          </section>
          <section className="front-not">
            <h2>What does not</h2>
            <ul>
              <li>Nobody has joined a server in the real game yet.</li>
              <li>There is no public download. You build it from the sources.</li>
              <li>There are no public accounts and no server list in the launcher.</li>
            </ul>
          </section>
        </div>
        <p>
          <Link to="/guide/about/status/">The whole state, part by part</Link>
        </p>

        <h2>The first step</h2>
        <p>
          What you can try today is a server on your own computer. It takes a build from the sources and a few
          commands, and you see it answer.
        </p>
        <p className="front-actions">
          <Link className="button button--primary" to="/guide/server/first-server/">
            Start your first server
          </Link>
          <Link to="pathname:///servers/" target="_self">
            See the public server list
          </Link>
        </p>
      </main>
    </Layout>
  );
}
