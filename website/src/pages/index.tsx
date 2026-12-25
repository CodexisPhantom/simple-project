import Link from '@docusaurus/Link';
import Layout from '@theme/Layout';

const ways = [
  {to: '/guide/players/', title: 'Play', text: 'Get the launcher, set it up and join a server.'},
  {to: '/guide/server-owner-guide/', title: 'Run a server', text: 'Anybody can. No key and no permission.'},
  {to: '/guide/resource-developer-guide/', title: 'Make resources', text: 'Scripts and pages that change what a server does.'},
];

export default function Home() {
  return (
    <Layout title="Documentation" description="How to play on SixM, run a server and make resources.">
      <main className="container front">
        <h1>SixM</h1>
        <p>A multiplayer platform where anybody can run a server. Source-available, and free for non-commercial use.</p>
        <p className="front-note">
          <strong>SixM is not finished.</strong> The server and the tools work. Nobody has joined a real game with
          it yet.
        </p>
        <ul>
          {ways.map((way) => (
            <li key={way.to}>
              <Link to={way.to}>
                <strong>{way.title}</strong>
                <span>{way.text}</span>
              </Link>
            </li>
          ))}
        </ul>
        <p>
          <Link to="pathname:///servers/" target="_self">
            See the public server list
          </Link>
        </p>
      </main>
    </Layout>
  );
}
